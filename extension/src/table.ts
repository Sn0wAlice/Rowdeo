import { randomUUID } from "node:crypto";
import * as vscode from "vscode";
import { savedPart } from "./account.ts";
import { agreeToRead } from "./billed.ts";
import { addressOf, type Connections } from "./connections.ts";
import type { ByTable } from "./byTable.ts";
import { chooseFormat } from "./chooseFormat.ts";
import { copyAs, rowPlaces, rowsJson, setFocus } from "./copy.ts";
import { exportTable } from "./export.ts";
import type { SavedFilters } from "./filters.ts";
import { follow } from "./follow.ts";
import { errorMessage, showError } from "./form.ts";
import { chooseButtons, chooseColumn, gridButtons, onButtons } from "./gridTools.ts";
import type {
  Batch,
  Change,
  Column,
  Connection,
  Editing,
  Exploration,
  ExploreRequest,
  FilterColumn,
  Format,
  FromTable,
  GridCommand,
  Part,
  Relation,
  TableRequest,
  TableView,
  Target,
  ToTable,
  Unsaved,
} from "./messages.ts";
import { openLink } from "./openLink.ts";
import { Preview } from "./preview.ts";
import { chooseFilter } from "./savedFilters.ts";
import { SidecarError, type Sidecar } from "./sidecar.ts";
import { webviewHtml, webviewRoot } from "./webview.ts";

/** Each page is a query of its own: an open tab holds no lock and no transaction. */
const PAGE_ROWS = 1000;

/** The tabs that show the rows of a table or view. */
export class TableTabs {
  readonly #extensionUri: vscode.Uri;
  readonly #sidecar: Sidecar;
  readonly #connections: Connections;
  readonly #filters: SavedFilters;
  readonly #formats: ByTable<Record<string, Format>>;
  /** How to show another view in the tabs that are open. */
  readonly #open = new Map<
    string,
    (view: TableView, filter: string | null, unsaved: Unsaved | null) => void
  >();
  readonly #preview = new Preview();

  constructor(
    extensionUri: vscode.Uri,
    sidecar: Sidecar,
    connections: Connections,
    filters: SavedFilters,
    formats: ByTable<Record<string, Format>>,
  ) {
    this.#extensionUri = extensionUri;
    this.#sidecar = sidecar;
    this.#connections = connections;
    this.#filters = filters;
    this.#formats = formats;
  }

  /**
   * A `filter` is for rows related to those of another tab, or found by a search. They have a tab of their own, one per
   * table: the user may be working in the other.
   *
   * A `preview`, after a click in a tree, gives its place to the next one unless the user keeps it.
   *
   * `unsaved`: changes to put back, of a tab that was closed.
   */
  show(
    connection: Connection,
    path: string[],
    icon: string,
    view: TableView = "rows",
    filter: string | null = null,
    preview = false,
    unsaved: Unsaved | null = null,
  ): void {
    const key = JSON.stringify([connection.id, path, filter !== null]);
    if (preview) {
      this.#preview.click(key, Date.now());
    } else {
      this.#preview.keep(key);
    }
    const again = this.#open.get(key);
    if (again) {
      again(view, filter, unsaved);
      return;
    }
    const title = `${path.at(-1) ?? ""}${filter === null ? "" : " (filtered)"}`;
    const root = webviewRoot(this.#extensionUri);
    const panel = vscode.window.createWebviewPanel(
      "rowdeo.table",
      title,
      vscode.ViewColumn.Active,
      { enableScripts: true, localResourceRoots: [root], retainContextWhenHidden: true },
    );
    panel.iconPath = new vscode.ThemeIcon(icon);
    const post = (message: ToTable): void => void panel.webview.postMessage(message);
    const showPreview = (): void => {
      post({ type: "preview", on: this.#preview.is(key) });
    };
    // The user may have turned previews off, for files and for the rest.
    const settings = vscode.workspace.getConfiguration("workbench.editor");
    if (preview && settings.get<boolean>("enablePreview") !== false) {
      this.#preview.open(
        key,
        () => {
          panel.dispose();
        },
        showPreview,
      );
    }
    const open = async (): Promise<void> => {
      const products = await this.#sidecar.products();
      const product = products.find(({ id }) => id === connection.driver);
      const canExplore = product?.capabilities.explore ?? false;
      const language = product?.syntax.language ?? "sql";
      // The path of a server starts with the database, which an open connection may name too.
      const { name } = this.#connections.get(savedPart(connection.id)) ?? connection;
      const place = [name, ...path.slice(0, -1)].join(" / ");
      const [address, colour] = [addressOf(connection), connection.colour ?? null];
      const where = { place, table: path.at(-1) ?? "", address, colour };
      post({ type: "open", canExplore, language, view, filter, unsaved, ...where });
      showSaved();
    };

    const askGrid = (type: GridCommand): void => {
      post({ type });
    };
    const showSaved = (): void => {
      const some = this.#filters.list(connection.id, path).length > 0;
      post({ type: "savedFilters", some });
    };
    let filterable = false;
    /** Once, after the first rows or numbers: they matter more. */
    const readFilters = async (sessionId: string): Promise<void> => {
      if (!filterable) {
        type Found = { columns: FilterColumn[]; days: boolean };
        const found = await this.#sidecar.request<Found>("filters", { sessionId, path });
        filterable = true;
        post({ type: "filters", ...found });
      }
    };
    let relations: Relation[] | undefined;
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
      more: object,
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
        const reply = await this.#sidecar.request(method, { sessionId, queryId, table, ...more });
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
    /** Apart from the rows, which can be read meanwhile. */
    let counting: string | undefined;
    const stopCount = async (): Promise<void> => {
      const queryId = counting;
      counting = undefined;
      if (queryId !== undefined) {
        await this.#sidecar.request("cancel", { queryId });
      }
    };
    const countRows = async (id: number, filter: string): Promise<void> => {
      await stopCount();
      const queryId = randomUUID();
      counting = queryId;
      let [rows, error]: [string | null, string] = [null, ""];
      try {
        const sessionId = await this.#connections.session(connection.id);
        await this.#sidecar.request("count", { sessionId, queryId, path, filter });
        for (let done = false; !done;) {
          const batch = await this.#sidecar.request<Batch>("fetch", { queryId, maxRows: 1 });
          rows ??= batch.rows[0]?.[0] ?? null;
          ({ done } = batch);
        }
      } catch (failure) {
        error = errorMessage(failure);
      }
      // Stopped, or asked again: the tab knows.
      if (counting === queryId) {
        counting = undefined;
        post({ type: "counted", id, rows, error });
      }
    };
    const load = async (request: TableRequest): Promise<void> => {
      const { id, filter, sort, offset, columns } = request;
      const limit = Math.max(PAGE_ROWS, request.limit ?? 0);
      if (offset === 0) {
        await stopCount().catch(() => undefined);
      }
      const table = { path, filter, sort, limit, offset };
      let count = 0;
      const sessionId = await read(
        id,
        "table",
        table,
        { columns },
        () => undefined,
        ({ columns, rows, missing }) => {
          count += rows.length;
          const json = JSON.stringify(rows);
          post({ type: "rows", id, columns, rows: json, missing, count: rows.length });
        },
      );
      if (sessionId === undefined) {
        return;
      }
      post({ type: "done", id, more: count === limit });
      if (offset > 0) {
        return;
      }
      try {
        const editing = await this.#sidecar.request<Editing>("editing", { sessionId, path });
        const readOnly = this.#connections.get(connection.id)?.readOnly ?? true;
        target = await readTarget();
        const mode = this.#connections.mode(connection);
        post({ type: "editing", id, readOnly, mode, editing, key: target.key });
        if (!relations) {
          const params = { sessionId, path };
          type Found = { relations: Relation[] };
          ({ relations } = await this.#sidecar.request<Found>("relations", params));
          post({ type: "relations", path, relations });
        }
        await readFilters(sessionId);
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
        {},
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
        await readFilters(sessionId).catch(showError);
      }
    };

    // What runs is what was reviewed, on the server it was reviewed for.
    let reviewed:
      { sessionId: string; path: string[]; columns: Column[]; changes: Change[] } | undefined;
    const review = async (columns: Column[], changes: Change[]): Promise<void> => {
      reviewed = undefined;
      const sessionId = await this.#connections.session(connection.id);
      const params = { sessionId, path, columns, changes };
      const { sql } = await this.#sidecar.request<{ sql: string }>("preview", params);
      reviewed = params;
      post({ type: "review", sql });
    };
    type Saved = Omit<Extract<ToTable, { type: "saved" }>, "type">;
    /** The end of the save that runs, for a tab that closes meanwhile. */
    let saving: Promise<Saved> | undefined;
    const save = async (): Promise<void> => {
      const params = reviewed;
      reviewed = undefined;
      if (params) {
        saving = this.#sidecar.request<Saved>("apply", params);
        try {
          const saved = await saving;
          if (unsaved) {
            const left = saved.error === null ? [] : unsaved.changes.slice(saved.applied);
            unsaved = left.length > 0 ? { ...unsaved, changes: left } : null;
          }
          post({ type: "saved", ...saved });
        } finally {
          saving = undefined;
        }
      }
    };

    /** VS Code cannot keep a tab from closing: its changes are offered again. */
    const offer = async (lost: Unsaved, applying: Promise<Saved> | undefined): Promise<void> => {
      let { changes } = lost;
      let why = "";
      if (applying) {
        const applied = await applying.catch((error: unknown) => ({
          applied: 0,
          error: errorMessage(error),
        }));
        if (applied.error === null) {
          return;
        }
        // They are applied in this order.
        changes = changes.slice(applied.applied);
        why = ` They could not be saved: ${applied.error}`;
      }
      const reopen = "Reopen with Changes";
      const number = `${String(changes.length)} unsaved change${changes.length === 1 ? "" : "s"}`;
      const question = `The tab of ${path.at(-1) ?? ""} was closed with ${number}.${why}`;
      if ((await vscode.window.showWarningMessage(question, reopen)) === reopen) {
        this.show(connection, path, icon, "rows", filter, false, { ...lost, changes });
      }
    };

    /** What the user wrote must not go away with the next click. */
    const keepIfFiltered = (written: string): void => {
      if (written !== (filter ?? "")) {
        this.#preview.keep(key);
      }
    };

    panel.webview.onDidReceiveMessage(async (message: FromTable) => {
      const refused = (error: unknown): void => {
        post({ type: "refused", message: errorMessage(error) });
      };
      switch (message.type) {
        case "ready":
          // VS Code may drop the focus of a page that was still loading, and nothing has it then.
          if (filter !== null && panel.active) {
            panel.reveal();
          }
          post(gridButtons());
          showPreview();
          post({ type: "formats", formats: this.#formats.get(connection.id, path) ?? {} });
          await open().catch(refused);
          break;
        case "explore":
          keepIfFiltered(message.filter);
          if (message.whole && !(await agreeToRead(connection, `all of ${path.at(-1) ?? ""}`))) {
            post({ type: "error", id: message.id, message: "The whole table was not read." });
            break;
          }
          await explore(message);
          break;
        case "load":
          keepIfFiltered(message.filter);
          if (message.sort) {
            this.#preview.keep(key);
          }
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
          setFocus(askGrid, message.focused);
          break;
        case "format": {
          const formatted = await chooseFormat(message, () => {
            panel.reveal();
          });
          if (formatted) {
            post(formatted);
            const kept = Object.entries(this.#formats.get(connection.id, path) ?? {});
            const others = kept.filter(([column]) => column !== message.column);
            const { format } = formatted;
            const next = Object.fromEntries<Format>(
              format ? [...others, [message.column, format]] : others,
            );
            const some = Object.keys(next).length > 0;
            await this.#formats.set(connection.id, path, some ? next : undefined);
          }
          break;
        }
        case "openLink":
          await openLink(message.url).catch(showError);
          break;
        case "json":
          post(await rowsJson(this.#sidecar, connection.driver, message));
          break;
        case "places":
          post(await rowPlaces(this.#sidecar, connection.driver, message));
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
        case "goToColumn": {
          const answer = await chooseColumn(message, () => {
            panel.reveal();
          });
          if (answer) {
            post(answer);
          }
          break;
        }
        case "chooseButtons":
          await chooseButtons().catch(showError);
          break;
        case "keep":
          this.#preview.keep(key);
          break;
        case "pending":
          this.#preview.keep(key);
          ({ unsaved } = message);
          panel.title = `${unsaved ? "● " : ""}${title}`;
          break;
        case "count":
          if (await agreeToRead(connection, `all of ${path.at(-1) ?? ""}`)) {
            await countRows(message.id, message.filter);
          } else {
            post({ type: "counted", id: message.id, rows: null, error: "" });
          }
          break;
        case "stopCount":
          await stopCount().catch(showError);
          break;
        case "follow":
          try {
            const sessionId = await this.#connections.session(connection.id);
            const refocus = (): void => {
              panel.reveal();
            };
            const known = relations ?? [];
            const other = await follow(this.#sidecar, sessionId, path, known, message, refocus);
            if (other) {
              this.show(connection, other.path, "table", "rows", other.filter);
            }
          } catch (error) {
            showError(error);
          }
          break;
        case "filter": {
          const { id, column, test } = message;
          try {
            const sessionId = await this.#connections.session(connection.id);
            const params = { sessionId, path, column, test };
            const { filter } = await this.#sidecar.request<{ filter: string }>("filter", params);
            post({ type: "filtered", id, filter, error: "" });
          } catch (error) {
            post({ type: "filtered", id, filter: null, error: errorMessage(error) });
          }
          break;
        }
        case "savedFilters":
          try {
            const chosen = await chooseFilter(this.#filters, connection.id, path, message.filter);
            if (chosen !== undefined) {
              post({ type: "useFilter", filter: chosen });
            }
          } catch (error) {
            showError(error);
          }
          showSaved();
          panel.reveal();
          break;
        case "review":
          await review(message.columns, message.changes).catch(refused);
          break;
        case "save":
          await save().catch(refused);
          break;
      }
    });
    this.#open.set(key, (nextView, nextFilter, back) => {
      if (back && unsaved) {
        const text = `${path.at(-1) ?? ""} is open again, with other changes. Save or discard them first.`;
        void vscode.window.showWarningMessage(text);
        void offer(back, undefined);
        panel.reveal();
        return;
      }
      // Also for a tab that is not ready yet, which asks for them when it is.
      [view, filter, unsaved] = [nextView, nextFilter, back ?? unsaved];
      panel.reveal();
      void open();
    });
    const buttons = onButtons(post);
    panel.onDidDispose(() => {
      buttons.dispose();
      this.#preview.closed(key);
      setFocus(askGrid, false);
      this.#open.delete(key);
      replaceBy(undefined).catch(() => undefined);
      stopCount().catch(() => undefined);
      if (unsaved) {
        void offer(unsaved, saving);
      }
    });
    panel.webview.html = webviewHtml(panel.webview, root, "table");
  }
}
