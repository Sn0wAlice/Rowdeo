import { randomUUID } from "node:crypto";
import * as vscode from "vscode";
import { excerpt, excerpts } from "./excerpt.ts";
import { errorMessage, showError } from "./form.ts";
import type {
  ColumnPair,
  ComparedSide,
  Connection,
  Difference,
  DifferenceCounts,
  DifferenceKind,
  Editing,
  FromCompare,
  SideName,
  SyncCounts,
  SyncSettings,
  ToCompare,
} from "./messages.ts";
import { SidecarError } from "./sidecar.ts";
import {
  nameOf,
  type QuerySource,
  type Services,
  type Sources,
  type TableSource,
} from "./sources.ts";
import { webviewHtml, webviewRoot } from "./webview.ts";

type Compared = TableSource | QuerySource;

export class Comparisons {
  readonly #services: Services;
  readonly #sources: Sources;
  /** Opens SQL in an editor, for a connection. */
  readonly #openSql: (connection: Connection, sql: string) => Promise<void>;

  constructor(
    services: Services,
    sources: Sources,
    openSql: (connection: Connection, sql: string) => Promise<void>,
  ) {
    this.#services = services;
    this.#sources = sources;
    this.#openSql = openSql;
  }

  /** Asks for the other side, then opens the page. */
  async start(left: Compared): Promise<void> {
    // Not with itself.
    const right = await this.#sources.pick(`Compare ${nameOf(left)} with`, left);
    if (right && (await this.#sources.prepare([left, right]))) {
      this.#show({ left, right });
    }
  }

  async #describe(source: Compared): Promise<ComparedSide> {
    const { sidecar, connections } = this.#services;
    const about = await this.#sources.describe(source);
    let sync: ComparedSide["sync"] = null;
    if ("path" in source && source.kind === "table") {
      const { connection, path } = source;
      const sessionId = await connections.session(connection.id);
      const language = await sidecar.language(connection.driver);
      // On MongoDB, documents are only changed from their own tab.
      const editing = await sidecar.request<Editing>("editing", { sessionId, path });
      const written = connection.readOnly ? "script" : editing.insert ? "write" : null;
      sync = language === "sql" ? written : null;
    }
    return { ...about, sync };
  }

  #show(sources: Record<SideName, Compared>): void {
    const { extensionUri, sidecar } = this.#services;
    const root = webviewRoot(extensionUri);
    const panel = vscode.window.createWebviewPanel(
      "rowdeo.compare",
      `Compare ${nameOf(sources.left)}`,
      vscode.ViewColumn.Active,
      { enableScripts: true, localResourceRoots: [root], retainContextWhenHidden: true },
    );
    panel.iconPath = new vscode.ThemeIcon("git-compare");
    let closed = false;
    const post = (message: ToCompare): void => {
      if (!closed) {
        void panel.webview.postMessage(message);
      }
    };

    let sides: Record<SideName, ComparedSide> | undefined;
    let pairs: ColumnPair[] = [];
    /** What the sidecar has open. */
    let current: { compareId: string; stop: AbortController } | undefined;
    // What runs is what was reviewed.
    let reviewed: { settings: SyncSettings; sql: string } | undefined;

    const release = (): void => {
      if (current) {
        const { compareId, stop } = current;
        current = undefined;
        stop.abort();
        sidecar.request("closeComparison", { compareId }).catch(() => undefined);
      }
    };
    const open = async (): Promise<void> => {
      const [left, right] = await Promise.all([
        this.#describe(sources.left),
        this.#describe(sources.right),
      ]);
      sides = { left, right };
      post({ type: "open", left, right });
    };
    const compare = async (chosen: ColumnPair[]): Promise<void> => {
      release();
      if (!sides) {
        return;
      }
      pairs = chosen;
      const own = { compareId: randomUUID(), stop: new AbortController() };
      const { signal } = own.stop;
      current = own;
      const { left, right } = sides;
      try {
        const found = await this.#sources.read(
          [sources.left, sources.right],
          signal,
          ([left = 0, right = 0]) => {
            post({ type: "progress", left, right });
          },
          ([leftId, rightId]) =>
            sidecar.request<DifferenceCounts>("compare", {
              compareId: own.compareId,
              left: { queryId: leftId, columns: left.columns },
              right: { queryId: rightId, columns: right.columns },
              pairs,
            }),
        );
        post(found && !signal.aborted ? { type: "found", ...found } : { type: "cancelled" });
      } catch (error) {
        const cancelled = error instanceof SidecarError && error.kind === "cancelled";
        const { aborted } = signal;
        if (!aborted) {
          release();
        }
        if (!cancelled && !aborted) {
          throw error;
        }
        post({ type: "cancelled" });
      }
    };
    const differences = async (kind: DifferenceKind, offset: number): Promise<void> => {
      if (current) {
        const { compareId } = current;
        const params = { compareId, kind, offset };
        const { rows } = await sidecar.request<{ rows: Difference[] }>("differences", params);
        post({ type: "differences", kind, rows: rows.map((row) => shorten(row, pairs)) });
      }
    };
    const sync = async <T>(method: string, settings: SyncSettings): Promise<T | undefined> => {
      const source = sources[settings.to];
      if (!current || !("path" in source)) {
        return undefined;
      }
      const sessionId = await this.#services.connections.session(source.connection.id);
      const { compareId } = current;
      return sidecar.request<T>(method, { compareId, sessionId, path: source.path, ...settings });
    };
    const review = async (settings: SyncSettings): Promise<void> => {
      reviewed = undefined;
      const answer = await sync<SyncCounts & { sql: string }>("reviewSync", settings);
      const source = sources[settings.to];
      if (answer && "path" in source) {
        const sessionId = await this.#services.connections.session(source.connection.id);
        const params = { sessionId, path: source.path };
        const { allOrNothing } = await sidecar.request<Editing>("editing", params);
        reviewed = { settings, sql: answer.sql };
        const write = sides?.[settings.to].sync === "write";
        post({ type: "review", ...answer, write, allOrNothing });
      }
    };
    const write = async (): Promise<void> => {
      if (!reviewed) {
        return;
      }
      const { settings } = reviewed;
      reviewed = undefined;
      const name = nameOf(sources[settings.to]);
      const result = await vscode.window.withProgress(
        { location: vscode.ProgressLocation.Notification, title: `Writing into ${name}` },
        () => sync<Written>("sync", settings),
      );
      if (result) {
        // What was found is not true any more.
        release();
        const ok = result.error === null;
        const message = outcome(result, name);
        post({ type: "written", ok, message });
        if (closed) {
          void (ok
            ? vscode.window.showInformationMessage(message)
            : vscode.window.showErrorMessage(message));
        }
      }
    };

    panel.webview.onDidReceiveMessage(async (message: FromCompare) => {
      try {
        switch (message.type) {
          case "ready":
            await open();
            break;
          case "compare":
            await compare(message.pairs);
            break;
          case "cancel":
            release();
            break;
          case "differences":
            await differences(message.kind, message.offset);
            break;
          case "review": {
            const { to, insert, update } = message;
            await review({ to, insert, update, delete: message.delete });
            break;
          }
          case "write":
            await write();
            break;
          case "script":
            if (reviewed) {
              const { settings, sql } = reviewed;
              const source = sources[settings.to];
              const path = "path" in source ? source.path : [];
              await this.#openSql(
                await this.#services.connections.at(source.connection, path),
                sql,
              );
            }
            break;
        }
      } catch (error) {
        if (closed) {
          showError(error);
        }
        post({ type: "refused", message: errorMessage(error) });
      }
    });
    panel.onDidDispose(() => {
      closed = true;
      release();
    });
    panel.webview.html = webviewHtml(panel.webview, root, "compare");
  }
}

/** Only what the page can show. */
function shorten({ left, right, changed }: Difference, pairs: ColumnPair[]): Difference {
  const short: Difference = { left: left && [], right: right && [], changed };
  for (const pair of pairs) {
    const [a, b] = [left?.[pair.left] ?? null, right?.[pair.right] ?? null];
    const both = left && right ? excerpts(a, b) : [excerpt(a), excerpt(b)];
    short.left?.push(both[0] ?? null);
    short.right?.push(both[1] ?? null);
  }
  return short;
}

interface Written extends SyncCounts {
  applied: number;
  error: string | null;
}

const some = (count: number, one: string): string =>
  `${count.toLocaleString("en-US")} ${one}${count === 1 ? "" : "s"}`;

/** What happened comes first, then what is in the table now. */
function outcome({ applied, error, remaining }: Written, name: string): string {
  if (error !== null) {
    return `${error}\nThe changes made before that stay in ${name}: ${applied.toLocaleString("en-US")}.`;
  }
  const left =
    remaining > 0
      ? `\n${some(remaining, "difference")} left for another time: compare again to go on.`
      : "";
  return `Wrote ${some(applied, "change")} into ${name}.${left}`;
}
