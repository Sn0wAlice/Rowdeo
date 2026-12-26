import { randomUUID } from "node:crypto";
import * as vscode from "vscode";
import type { Connections } from "./connections.ts";
import { errorMessage } from "./form.ts";
import type {
  Batch,
  Change,
  Connection,
  Editing,
  FromTable,
  TableRequest,
  ToTable,
} from "./messages.ts";
import { SidecarError, type Sidecar } from "./sidecar.ts";
import { webviewHtml, webviewRoot } from "./webview.ts";

/** Each page is a query of its own: an open tab holds no lock and no transaction. */
const PAGE_ROWS = 1000;

/** The tabs that show the rows of a table or view. */
export class TableTabs {
  readonly #extensionUri: vscode.Uri;
  readonly #sidecar: Sidecar;
  readonly #connections: Connections;
  readonly #open = new Map<string, vscode.WebviewPanel>();

  constructor(extensionUri: vscode.Uri, sidecar: Sidecar, connections: Connections) {
    this.#extensionUri = extensionUri;
    this.#sidecar = sidecar;
    this.#connections = connections;
  }

  show(connection: Connection, path: string[], icon: string): void {
    const key = JSON.stringify([connection.id, ...path]);
    const open = this.#open.get(key);
    if (open) {
      open.reveal();
      return;
    }
    const root = webviewRoot(this.#extensionUri);
    const panel = vscode.window.createWebviewPanel(
      "rowdeo.table",
      path.at(-1) ?? "",
      vscode.ViewColumn.Active,
      { enableScripts: true, localResourceRoots: [root], retainContextWhenHidden: true },
    );
    panel.iconPath = new vscode.ThemeIcon(icon);
    this.#open.set(key, panel);
    const post = (message: ToTable): void => void panel.webview.postMessage(message);

    // The query whose rows the tab waits for. Answers to any other are ignored.
    let running: string | undefined;
    const replaceBy = async (queryId: string | undefined): Promise<void> => {
      const previous = running;
      running = queryId;
      if (previous !== undefined) {
        await this.#sidecar.request("cancel", { queryId: previous });
      }
    };
    const load = async ({ id, filter, sort, offset }: TableRequest): Promise<void> => {
      const queryId = randomUUID();
      const current = (): boolean => running === queryId;
      try {
        await replaceBy(queryId);
        const sessionId = await this.#connections.session(connection.id);
        if (!current()) {
          return;
        }
        const table = { path, filter, sort, limit: PAGE_ROWS, offset };
        await this.#sidecar.request("table", { sessionId, queryId, table });
        let count = 0;
        for (let done = false; !done;) {
          const batch = await this.#sidecar.request<Batch>("fetch", {
            queryId,
            maxRows: PAGE_ROWS,
          });
          if (!current()) {
            return;
          }
          const { columns, rows } = batch;
          done = batch.done;
          count += rows.length;
          post({ type: "rows", id, columns, rows: JSON.stringify(rows), count: rows.length });
        }
        running = undefined;
        post({ type: "done", id, more: count === PAGE_ROWS });
        if (offset === 0) {
          const editing = await this.#sidecar.request<Editing>("editing", { sessionId, path });
          const readOnly = this.#connections.get(connection.id)?.readOnly ?? true;
          post({ type: "editing", id, readOnly, editing });
        }
      } catch (error) {
        // The tab knows about its own Cancel.
        const asked = !current() && error instanceof SidecarError && error.kind === "cancelled";
        // Also after the rows: the webview ignores the errors of an older request.
        if (!asked && (current() || running === undefined)) {
          running = undefined;
          post({ type: "error", id, message: errorMessage(error) });
        }
      }
    };

    // What runs is what was reviewed, on the server it was reviewed for.
    let reviewed: { sessionId: string; path: string[]; changes: Change[] } | undefined;
    const review = async (changes: Change[]): Promise<void> => {
      reviewed = undefined;
      const sessionId = await this.#connections.session(connection.id);
      const params = { sessionId, path, changes };
      const { sql } = await this.#sidecar.request<{ sql: string }>("preview", params);
      reviewed = params;
      post({ type: "review", sql });
    };
    const save = async (): Promise<void> => {
      const params = reviewed;
      reviewed = undefined;
      if (params) {
        type Saved = Omit<Extract<ToTable, { type: "saved" }>, "type">;
        post({ type: "saved", ...(await this.#sidecar.request<Saved>("apply", params)) });
      }
    };

    panel.webview.onDidReceiveMessage(async (message: FromTable) => {
      const refused = (error: unknown): void => {
        post({ type: "refused", message: errorMessage(error) });
      };
      switch (message.type) {
        case "load":
          await load(message);
          break;
        case "cancel":
          await replaceBy(undefined).catch((error: unknown) => {
            void vscode.window.showErrorMessage(
              `Rowdeo could not cancel the query: ${errorMessage(error)}`,
            );
          });
          break;
        case "pending":
          panel.title = `${message.count > 0 ? "● " : ""}${path.at(-1) ?? ""}`;
          break;
        case "review":
          await review(message.changes).catch(refused);
          break;
        case "save":
          await save().catch(refused);
          break;
      }
    });
    panel.onDidDispose(() => {
      this.#open.delete(key);
      replaceBy(undefined).catch(() => undefined);
    });
    panel.webview.html = webviewHtml(panel.webview, root, "table");
  }
}
