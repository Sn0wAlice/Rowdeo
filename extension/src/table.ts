import { randomUUID } from "node:crypto";
import * as vscode from "vscode";
import type { Connections } from "./connections.ts";
import { copyAs, rowsJson, setFocus } from "./copy.ts";
import { exportTable } from "./export.ts";
import { errorMessage, showError } from "./form.ts";
import type {
  Batch,
  Change,
  Connection,
  Editing,
  Exploration,
  ExploreRequest,
  FromTable,
  Part,
  TableRequest,
  TableView,
  Target,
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
  /** How to show another view in the tabs that are open. */
  readonly #open = new Map<string, (view: TableView) => void>();

  constructor(extensionUri: vscode.Uri, sidecar: Sidecar, connections: Connections) {
    this.#extensionUri = extensionUri;
    this.#sidecar = sidecar;
    this.#connections = connections;
  }

  show(connection: Connection, path: string[], icon: string, view: TableView = "rows"): void {
    const key = JSON.stringify([connection.id, ...path]);
    const again = this.#open.get(key);
    if (again) {
      again(view);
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
    const post = (message: ToTable): void => void panel.webview.postMessage(message);
    const open = async (view: TableView): Promise<void> => {
      const products = await this.#sidecar.products();
      const product = products.find(({ id }) => id === connection.driver);
      post({ type: "open", canExplore: product?.capabilities.explore ?? false, view });
    };

    const askSelection = (): void => {
      post({ type: "copyAs" });
    };
    let target: Target | undefined;
    const readTarget = async (): Promise<Target> => {
      const sessionId = await this.#connections.session(connection.id);
      return this.#sidecar.request<Target>("target", { sessionId, path });
    };

    // The query whose rows the tab waits for. Answers to any other are ignored.
    let running: string | undefined;
    const replaceBy = async (queryId: string | undefined): Promise<void> => {
      const previous = running;
      running = queryId;
      if (previous !== undefined) {
        await this.#sidecar.request("cancel", { queryId: previous });
      }
    };
    /** Runs what `method` opens to its end. Undefined when something else took its place. */
    const read = async (
      id: number,
      method: "table" | "explore",
      table: object,
      opened: (reply: unknown) => void,
      receive: (batch: Batch) => void,
    ): Promise<string | undefined> => {
      const queryId = randomUUID();
      const current = (): boolean => running === queryId;
      try {
        await replaceBy(queryId);
        const sessionId = await this.#connections.session(connection.id);
        if (!current()) {
          return undefined;
        }
        const reply = await this.#sidecar.request(method, { sessionId, queryId, table });
        if (current()) {
          opened(reply);
        }
        for (let done = false; !done;) {
          const batch = await this.#sidecar.request<Batch>("fetch", {
            queryId,
            maxRows: PAGE_ROWS,
          });
          if (!current()) {
            return undefined;
          }
          done = batch.done;
          receive(batch);
        }
        running = undefined;
        return sessionId;
      } catch (error) {
        // The tab knows about its own Cancel.
        const asked = !current() && error instanceof SidecarError && error.kind === "cancelled";
        if (!asked && (current() || running === undefined)) {
          running = undefined;
          post({ type: "error", id, message: errorMessage(error) });
        }
        return undefined;
      }
    };
    const load = async ({ id, filter, sort, offset }: TableRequest): Promise<void> => {
      const table = { path, filter, sort, limit: PAGE_ROWS, offset };
      let count = 0;
      const sessionId = await read(
        id,
        "table",
        table,
        () => undefined,
        ({ columns, rows }) => {
          count += rows.length;
          post({ type: "rows", id, columns, rows: JSON.stringify(rows), count: rows.length });
        },
      );
      if (sessionId === undefined) {
        return;
      }
      post({ type: "done", id, more: count === PAGE_ROWS });
      if (offset > 0) {
        return;
      }
      try {
        const editing = await this.#sidecar.request<Editing>("editing", { sessionId, path });
        const readOnly = this.#connections.get(connection.id)?.readOnly ?? true;
        target = await readTarget();
        post({ type: "editing", id, readOnly, editing, key: target.key });
      } catch (error) {
        // The webview ignores the errors of an older request.
        if (running === undefined) {
          post({ type: "error", id, message: errorMessage(error) });
        }
      }
    };
    const explore = async ({ id, filter, whole }: ExploreRequest): Promise<void> => {
      let parts: Part[] = [];
      const sessionId = await read(
        id,
        "explore",
        { path, filter, whole },
        (reply) => {
          post({ type: "exploring", id, exploration: reply as Exploration });
        },
        ({ statement, rows, statementDone }) => {
          parts.push(...(rows as Part[]));
          if (statementDone) {
            post({ type: "explored", id, index: statement, parts });
            parts = [];
          }
        },
      );
      if (sessionId !== undefined) {
        post({ type: "done", id, more: false });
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
        case "ready":
          await open(view).catch(refused);
          break;
        case "explore":
          await explore(message);
          break;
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
        case "focus":
          setFocus(askSelection, message.focused);
          break;
        case "json":
          post(await rowsJson(this.#sidecar, connection.driver, message));
          break;
        case "copyAs":
        case "copyRefused":
          try {
            target ??= await readTarget();
            await copyAs(
              this.#sidecar,
              connection.driver,
              message,
              () => {
                panel.reveal();
              },
              target,
            );
          } catch (error) {
            showError(error);
          }
          break;
        case "export":
          await exportTable(this.#sidecar, this.#connections, connection, path, message).catch(
            showError,
          );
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
    this.#open.set(key, (next) => {
      panel.reveal();
      void open(next);
    });
    panel.onDidDispose(() => {
      setFocus(askSelection, false);
      this.#open.delete(key);
      replaceBy(undefined).catch(() => undefined);
    });
    panel.webview.html = webviewHtml(panel.webview, root, "table");
  }
}
