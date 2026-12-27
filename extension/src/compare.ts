import { randomUUID } from "node:crypto";
import * as vscode from "vscode";
import type { Connections } from "./connections.ts";
import { confirmWrites } from "./documents.ts";
import { excerpt, excerpts } from "./excerpt.ts";
import { errorMessage, showError } from "./form.ts";
import { askParameters, type Launch } from "./launch.ts";
import type {
  Batch,
  Column,
  ColumnPair,
  ComparedSide,
  Connection,
  Difference,
  DifferenceCounts,
  DifferenceKind,
  Editing,
  FromCompare,
  Node,
  SideName,
  SyncCounts,
  SyncSettings,
  Target,
  ToCompare,
} from "./messages.ts";
import { pickTable, sampleTable } from "./pick.ts";
import { SidecarError, type Sidecar } from "./sidecar.ts";
import { webviewHtml, webviewRoot } from "./webview.ts";

const PROGRESS_MS = 500;

/** Where the rows of a side come from. A query runs again for each comparison. */
export type Source =
  | { connection: Connection; path: string[]; kind: Node["kind"] }
  | {
      connection: Connection;
      sql: string;
      name: string;
      /** Asked once for the page. */
      parameters?: Launch["parameters"];
    };

interface Services {
  extensionUri: vscode.Uri;
  sidecar: Sidecar;
  connections: Connections;
}

const nameOf = (source: Source): string => ("path" in source ? source.path.join(".") : source.name);

export class Comparisons {
  readonly #services: Services;
  readonly #connectionOf: (uri: vscode.Uri) => Connection | undefined;
  /** Opens SQL in an editor, for a connection. */
  readonly #openSql: (connection: Connection, sql: string) => Promise<void>;

  constructor(
    services: Services,
    connectionOf: (uri: vscode.Uri) => Connection | undefined,
    openSql: (connection: Connection, sql: string) => Promise<void>,
  ) {
    this.#services = services;
    this.#connectionOf = connectionOf;
    this.#openSql = openSql;
  }

  /** Asks for the other side, then opens the page. */
  async start(left: Source): Promise<void> {
    const title = `Compare ${nameOf(left)} with`;
    // Not with itself.
    const queries = this.#queries().filter(
      ({ sql, connection }) =>
        !("sql" in left && left.sql.trim() === sql.trim() && left.connection.id === connection.id),
    );
    const table = { label: "A Table…", description: "Of any connection", query: undefined };
    const picked = await vscode.window.showQuickPick(
      [
        table,
        ...queries.map((query) => ({
          label: query.name,
          description: `Query on ${query.connection.name}`,
          query,
        })),
      ],
      {
        title,
        placeHolder:
          queries.length > 0
            ? "Choose a table, or an open SQL file"
            : "To compare with a query, open its SQL file and choose its connection first",
      },
    );
    if (!picked) {
      return;
    }
    const { extensionUri, sidecar, connections } = this.#services;
    const right: Source | undefined =
      picked.query ?? (await pickTable(extensionUri, sidecar, connections, title));
    if (!right) {
      return;
    }
    const writing = [];
    for (const source of [left, right]) {
      if ("sql" in source && (await this.#canWrite(source.connection))) {
        writing.push({ name: source.connection.name, sql: source.sql });
      }
    }
    if (writing.length > 0 && !(await confirmWrites(writing))) {
      return;
    }
    for (const source of [left, right]) {
      if ("sql" in source) {
        const { connection, sql } = source;
        const parameters = await askParameters(sidecar, connections, connection, sql);
        if (!parameters) {
          return;
        }
        source.parameters = parameters;
      }
    }
    this.#show({ left, right });
  }

  /** The open SQL files that have a connection. */
  #queries(): { connection: Connection; sql: string; name: string }[] {
    return vscode.workspace.textDocuments.flatMap((document) => {
      const connection = this.#connectionOf(document.uri);
      const sql = document.getText();
      if (document.languageId !== "sql" || document.isClosed || !connection || !sql.trim()) {
        return [];
      }
      return [{ connection, sql, name: document.uri.path.split("/").at(-1) ?? "Query" }];
    });
  }

  /** Nothing can keep a query from writing there. */
  async #canWrite({ driver }: Connection): Promise<boolean> {
    const products = await this.#services.connections.products();
    return products.find(({ id }) => id === driver)?.readOnly !== true;
  }

  /** A query runs where the server refuses writes, even on a read-write connection. */
  async #withSession<T>(source: Source, use: (sessionId: string) => Promise<T>): Promise<T> {
    const { sidecar, connections } = this.#services;
    const { connection } = source;
    if ("path" in source || connection.readOnly || (await this.#canWrite(connection))) {
      return use(await connections.session(connection.id));
    }
    const sessionId = await connections.openReadOnly(connection.id);
    try {
      return await use(sessionId);
    } finally {
      sidecar.request("disconnect", { sessionId }).catch(() => undefined);
    }
  }

  async #describe(source: Source): Promise<ComparedSide> {
    const { sidecar } = this.#services;
    const { connection } = source;
    const about = {
      name: nameOf(source),
      connection: connection.name,
      readOnly: connection.readOnly,
    };
    if ("sql" in source) {
      const columns = await this.#withSession(source, (id) => this.#columns(id, source));
      return { ...about, columns, key: [], sync: null };
    }
    const { path, kind } = source;
    return this.#withSession(source, async (sessionId) => {
      const params = { sessionId, path };
      const sample = await sampleTable(sidecar, sessionId, path, 1);
      const target = await sidecar.request<Target>("target", params);
      const columns = sample.columns.filter(({ name }) => name !== target.rowid);
      const has = (name: string): boolean => columns.some((column) => column.name === name);
      let sync: ComparedSide["sync"] = null;
      if (kind === "table") {
        // A connection can only be read-only where Rowdeo can also write.
        const editing = await sidecar.request<Editing>("editing", params);
        sync = connection.readOnly ? "script" : editing.insert ? "write" : null;
      }
      return { ...about, columns, key: target.key.every(has) ? target.key : [], sync };
    });
  }

  /** Of the result of a query, which is stopped after its first row. */
  async #columns(
    sessionId: string,
    { sql, parameters }: Extract<Source, { sql: string }>,
  ): Promise<Column[]> {
    const { sidecar } = this.#services;
    const queryId = randomUUID();
    await sidecar.request("query", { sessionId, queryId, sql, parameters });
    try {
      for (;;) {
        const batch = await sidecar.request<Batch>("fetch", { queryId, maxRows: 1 });
        if (batch.columns?.length) {
          return batch.columns;
        }
        if (batch.done) {
          throw new Error("This query returns no rows to compare.");
        }
      }
    } finally {
      sidecar.request("cancel", { queryId }).catch(() => undefined);
    }
  }

  #show(sources: Record<SideName, Source>): void {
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
    /** What the sidecar has open: a comparison, and its queries until they are read. */
    let current: { compareId: string; queries: string[]; stopped: boolean } | undefined;
    // What runs is what was reviewed.
    let reviewed: { settings: SyncSettings; sql: string } | undefined;

    const release = (): void => {
      if (current) {
        const { compareId, queries } = current;
        current.stopped = true;
        current = undefined;
        for (const queryId of queries) {
          sidecar.request("cancel", { queryId }).catch(() => undefined);
        }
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
      const [left, right] = [randomUUID(), randomUUID()];
      const own = { compareId: randomUUID(), queries: [left, right], stopped: false };
      current = own;
      const read = (queryId: string): Promise<number> =>
        sidecar.request<{ rows: number }>("progress", { queryId }).then(({ rows }) => rows);
      const timer = setInterval(() => {
        Promise.all([read(left), read(right)]).then(
          ([left, right]) => {
            post({ type: "progress", left, right });
          },
          () => undefined,
        );
      }, PROGRESS_MS);
      const { columns } = sides.left;
      const others = sides.right.columns;
      try {
        const found = await this.#withSession(sources.left, (leftSession) =>
          this.#withSession(sources.right, async (rightSession) => {
            await Promise.all([
              this.#open(sources.left, leftSession, left),
              this.#open(sources.right, rightSession, right),
            ]);
            if (own.stopped) {
              // Asked before the sidecar knew the queries.
              for (const queryId of own.queries) {
                await sidecar.request("cancel", { queryId });
              }
              return undefined;
            }
            return sidecar.request<DifferenceCounts>("compare", {
              compareId: own.compareId,
              left: { queryId: left, columns },
              right: { queryId: right, columns: others },
              pairs,
            });
          }),
        );
        own.queries = [];
        post(found && !own.stopped ? { type: "found", ...found } : { type: "cancelled" });
      } catch (error) {
        const cancelled = error instanceof SidecarError && error.kind === "cancelled";
        if (!own.stopped) {
          release();
        }
        if (!cancelled && !own.stopped) {
          throw error;
        }
        post({ type: "cancelled" });
      } finally {
        clearInterval(timer);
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
              await this.#openSql(sources[settings.to].connection, sql);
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

  #open(source: Source, sessionId: string, queryId: string): Promise<unknown> {
    const { sidecar } = this.#services;
    if ("sql" in source) {
      const { sql, parameters } = source;
      return sidecar.request("query", { sessionId, queryId, sql, parameters });
    }
    // Without a limit.
    const table = { path: source.path, filter: "", sort: null, limit: 0, offset: 0 };
    return sidecar.request("table", { sessionId, queryId, table });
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
