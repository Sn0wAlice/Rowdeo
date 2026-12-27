import { randomUUID } from "node:crypto";
import * as vscode from "vscode";
import { errorMessage, showError } from "./form.ts";
import type { Combination, CombinedSource, FromCombine, ToCombine } from "./messages.ts";
import { SidecarError } from "./sidecar.ts";
import { distinctNames } from "./names.ts";
import type { Services, Source, Sources } from "./sources.ts";
import { webviewHtml, webviewRoot } from "./webview.ts";

interface Chosen {
  source: Source;
  about: CombinedSource;
}

/** The page that joins two sources, or stacks several ones. */
export class Combinations {
  readonly #services: Services;
  readonly #sources: Sources;
  /** Shows the rows of a query that is open. */
  readonly #showRows: (queryId: string, name: string) => Promise<void>;

  constructor(
    services: Services,
    sources: Sources,
    showRows: (queryId: string, name: string) => Promise<void>,
  ) {
    this.#services = services;
    this.#sources = sources;
    this.#showRows = showRows;
  }

  /** Asks for the sources that are missing, then opens the page. */
  async start(given?: Source): Promise<void> {
    const chosen: Chosen[] = [];
    try {
      const first = given
        ? await this.#prepare(given)
        : await this.#pick("First table, query or file");
      if (first) {
        chosen.push(first);
        const second = await this.#pick(`Join or stack ${first.about.name} with`);
        if (second) {
          chosen.push(second);
        }
      }
    } finally {
      if (chosen.length < 2) {
        chosen.forEach(close);
      }
    }
    if (chosen.length === 2) {
      this.#show(chosen);
    }
  }

  async #pick(title: string): Promise<Chosen | undefined> {
    const source = await this.#sources.pickAny(title);
    return source && this.#prepare(source);
  }

  async #prepare(source: Source): Promise<Chosen | undefined> {
    if (!(await this.#sources.prepare([source]))) {
      return undefined;
    }
    try {
      const about = await vscode.window.withProgress(
        { location: vscode.ProgressLocation.Window, title: "Reading the columns…" },
        () => this.#sources.describe(source),
      );
      return { source, about: { ...about, header: "file" in source ? source.file.header : null } };
    } catch (error) {
      close({ source });
      throw error;
    }
  }

  #show(chosen: Chosen[]): void {
    const { extensionUri, sidecar } = this.#services;
    const root = webviewRoot(extensionUri);
    const panel = vscode.window.createWebviewPanel(
      "rowdeo.combine",
      "Join or Stack",
      vscode.ViewColumn.Active,
      { enableScripts: true, localResourceRoots: [root], retainContextWhenHidden: true },
    );
    panel.iconPath = new vscode.ThemeIcon("combine");
    let closed = false;
    let stop: AbortController | undefined;
    const post = (message: ToCombine): void => {
      if (!closed) {
        void panel.webview.postMessage(message);
      }
    };
    /** Two files may have the same name. */
    const names = (): string[] => distinctNames(chosen.map(({ about }) => about.name));
    const showSources = (): void => {
      const own = names();
      const sources = chosen.map(({ about }, at) => ({ ...about, name: own[at] ?? about.name }));
      post({ type: "sources", sources });
    };
    const add = async (): Promise<void> => {
      const added = await this.#pick("Add a table, a query or a file");
      if (!added) {
        // The page keeps what was chosen there.
        post({ type: "cancelled" });
        return;
      }
      if (closed) {
        close(added);
        return;
      }
      chosen.push(added);
      showSources();
    };
    const reopen = async (index: number, header: boolean): Promise<void> => {
      const old = chosen[index];
      if (!old || !("file" in old.source)) {
        return;
      }
      const { file, table } = old.source;
      const again = await this.#prepare({ file: await file.reopen(header), table });
      if (again) {
        close(old);
        chosen[index] = again;
        if (closed) {
          close(again);
        }
      }
      showSources();
    };
    const combine = async (how: Combination): Promise<void> => {
      stop?.abort();
      const stopper = new AbortController();
      const { signal } = stopper;
      stop = stopper;
      const queryId = randomUUID();
      const cancel = (): void => {
        sidecar.request("cancel", { queryId }).catch(() => undefined);
      };
      signal.addEventListener("abort", cancel);
      try {
        const own = names();
        const done = await this.#sources.read(
          chosen.map(({ source }) => source),
          signal,
          (rows) => {
            post({ type: "progress", rows });
          },
          async (queryIds) => {
            const sources = chosen.map(({ about }, at) => ({
              queryId: queryIds[at],
              name: own[at],
              columns: about.columns,
            }));
            await sidecar.request("combine", { queryId, sources, how });
            return true;
          },
        );
        if (!done || signal.aborted) {
          post({ type: "cancelled" });
          return;
        }
        // From here the results view reads the rows, and can cancel them.
        signal.removeEventListener("abort", cancel);
        const verb = how.type === "join" ? "joined" : "stacked";
        await this.#showRows(queryId, `${own.join(", ")} ${verb}`);
        post({ type: "done" });
      } catch (error) {
        const cancelled = error instanceof SidecarError && error.kind === "cancelled";
        if (!cancelled && !signal.aborted) {
          throw error;
        }
        post({ type: "cancelled" });
      } finally {
        if (stop === stopper) {
          stop = undefined;
        }
      }
    };

    panel.webview.onDidReceiveMessage(async (message: FromCombine) => {
      try {
        switch (message.type) {
          case "ready":
            showSources();
            break;
          case "add":
            await add();
            break;
          case "remove":
            chosen.splice(message.source, 1).forEach(close);
            showSources();
            break;
          case "header":
            await reopen(message.source, message.header);
            break;
          case "combine":
            await combine(message.how);
            break;
          case "cancel":
            stop?.abort();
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
      stop?.abort();
      chosen.forEach(close);
    });
    panel.webview.html = webviewHtml(panel.webview, root, "combine");
  }
}

/** The sidecar keeps a file open until then. */
function close({ source }: { source: Source }): void {
  if ("file" in source) {
    source.file.close().catch(() => undefined);
  }
}
