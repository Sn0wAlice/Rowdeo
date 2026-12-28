import { randomUUID } from "node:crypto";
import * as vscode from "vscode";
import { agreeToRead } from "./billed.ts";
import type { Connections } from "./connections.ts";
import { pickDataFile } from "./dataFile.ts";
import { count } from "./export.ts";
import { errorMessage, showError } from "./form.ts";
import type {
  Column,
  Connection,
  FromImport,
  ImportSettings,
  Language,
  Target,
  ToImport,
} from "./messages.ts";
import { pickTable, sampleTable, type Sample } from "./pick.ts";
import { SidecarError, type Sidecar } from "./sidecar.ts";
import { webviewHtml, webviewRoot } from "./webview.ts";

const PROGRESS_MS = 500;
/** Rows that tell the types of a new table, and those of them that the page shows. */
const SAMPLE_ROWS = 1000;
/** Documents that tell the fields of a collection. */
const SAMPLE_DOCUMENTS = 100;
const SHOWN_ROWS = 20;
/** Characters of a value in the page. */
const SHOWN_TEXT = 200;

/** Where the rows come from. */
interface Source {
  /** Of the file or the table. */
  name: string;
  sessionId: string;
  product: string;
  /** The sheets of a workbook, or the only table. `columns` when they are known already. */
  tables: { path: string[]; columns?: Column[] }[];
  /** Whether the first line of a CSV file holds the names. */
  header: boolean | null;
  /** The same file, read another way. */
  reopen?: (header: boolean) => Promise<Source>;
  close: () => Promise<unknown>;
}

/** Where the rows go. */
interface Destination {
  connection: Connection;
  /** The table, or what will hold the new one. */
  path: string[];
  create: boolean;
}

export class Imports {
  readonly #extensionUri: vscode.Uri;
  readonly #sidecar: Sidecar;
  readonly #connections: Connections;
  readonly #openTable: (connection: Connection, path: string[]) => void;
  /** The tree does not show the new table yet. */
  readonly #created: () => void;

  constructor(
    extensionUri: vscode.Uri,
    sidecar: Sidecar,
    connections: Connections,
    openTable: (connection: Connection, path: string[]) => void,
    created: () => void,
  ) {
    this.#extensionUri = extensionUri;
    this.#sidecar = sidecar;
    this.#connections = connections;
    this.#openTable = openTable;
    this.#created = created;
  }

  /** Asks for the source, then opens the page. */
  async start(into: Destination): Promise<void> {
    const language = await this.#sidecar.language(into.connection.driver);
    const made = language === "mongodb" ? "a new collection" : "a new table";
    const name = into.create ? made : (into.path.at(-1) ?? "");
    const picked = await vscode.window.showQuickPick(
      [
        { label: "File…", description: "CSV, Excel, Parquet, Avro or Arrow", file: true },
        { label: "Another Table…", description: "Of any connection", file: false },
      ],
      { title: `Import into ${name}`, placeHolder: "Where are the rows?" },
    );
    if (picked) {
      const source = await (picked.file
        ? pickDataFile(this.#sidecar, "Choose a file to import", "Import")
        : this.#pickTable(into, language));
      if (source) {
        this.#show(source, into, language);
      }
    }
  }

  async #pickTable(into: Destination, language: Language): Promise<Source | undefined> {
    const title = "Import the rows of";
    const picked = await pickTable(this.#extensionUri, this.#sidecar, this.#connections, title);
    if (!picked) {
      return undefined;
    }
    const { connection, path, kind } = picked;
    // MongoDB would read what was just written, and never end.
    const { driver, host, port } = into.connection;
    const isNear =
      connection.driver === driver && connection.host === host && connection.port === port;
    if (language === "mongodb" && !into.create && isNear && path[0] === into.path[0]) {
      if (kind === "view" || path[1] === into.path[1]) {
        throw new Error(
          "Import it into a new collection: it may read this one, and would then never end.",
        );
      }
    }
    const isItself = !into.create && path.join("\0") === into.path.join("\0");
    if (isItself && connection.id === into.connection.id) {
      throw new Error("Choose another table: this one would be copied into itself.");
    }
    if (!(await agreeToRead(connection, `all of ${path.at(-1) ?? ""}`))) {
      return undefined;
    }
    return {
      name: path.at(-1) ?? "",
      sessionId: await this.#connections.session(connection.id),
      product: connection.driver,
      tables: [{ path }],
      header: null,
      close: () => Promise.resolve(),
    };
  }

  #show(first: Source, into: Destination, language: Language): void {
    const { connection, create } = into;
    const name = into.path.at(-1) ?? "";
    const root = webviewRoot(this.#extensionUri);
    const panel = vscode.window.createWebviewPanel(
      "rowdeo.import",
      create ? "Import" : `Import into ${name}`,
      vscode.ViewColumn.Active,
      { enableScripts: true, localResourceRoots: [root], retainContextWhenHidden: true },
    );
    panel.iconPath = new vscode.ThemeIcon("arrow-circle-down");
    let closed = false;
    const post = (message: ToImport): void => {
      if (!closed) {
        void panel.webview.postMessage(message);
      }
    };

    let source = first;
    let table = 0;
    let sample: Sample = { columns: [], rows: [], missing: [] };
    let written = into.path;
    // What runs is what was reviewed, on the server it was reviewed for.
    let reviewed: { sessionId: string; destination: object; path: string[] } | undefined;
    let running = false;

    const close = (): void => {
      source.close().catch(() => undefined);
    };
    const open = async (): Promise<void> => {
      const documents = language === "mongodb" ? SAMPLE_DOCUMENTS : 1;
      const columns = create ? [] : await this.#writable(into, documents);
      post({ type: "open", into: name, connection: connection.name, language, create, columns });
      await read();
    };
    const read = async (): Promise<void> => {
      reviewed = undefined;
      const from = source.tables[table];
      if (!from) {
        throw new Error("There is nothing to import in this file.");
      }
      sample = await sampleTable(this.#sidecar, source.sessionId, from.path, SAMPLE_ROWS);
      sample.columns = from.columns ?? sample.columns;
      let types: string[] = [];
      if (create || language === "mongodb") {
        const sessionId = await this.#connections.session(connection.id);
        const params = { sessionId, source: { product: source.product, ...sample } };
        ({ types } = await this.#sidecar.request<{ types: string[] }>("importTypes", params));
      }
      const rows = sample.rows
        .slice(0, SHOWN_ROWS)
        .map((row) => row.map((value) => value?.slice(0, SHOWN_TEXT) ?? null));
      post({
        type: "source",
        name: source.name,
        tables: source.tables.map(({ path }) => path.at(-1) ?? ""),
        table,
        header: source.header,
        columns: sample.columns,
        rows,
        types,
      });
    };
    const reread = async (next: number, header: boolean | null): Promise<void> => {
      if (header !== null && header !== source.header && source.reopen) {
        const again = await source.reopen(header);
        close();
        source = again;
        if (closed) {
          close();
          return;
        }
      }
      table = next;
      await read();
    };
    const review = async ({ name, columns, from, emptyIsNull }: ImportSettings): Promise<void> => {
      reviewed = undefined;
      const path = create ? [...into.path, name] : into.path;
      const destination = { table: { path, create, columns }, from, emptyIsNull };
      const sessionId = await this.#connections.session(connection.id);
      const params = {
        sessionId,
        source: {
          product: source.product,
          columns: sample.columns,
          rows: sample.rows.slice(0, 5),
          missing: sample.missing.filter(([row]) => row < 5),
        },
        destination,
      };
      type Review = Omit<Extract<ToImport, { type: "review" }>, "type">;
      const answer = await this.#sidecar.request<Review>("reviewImport", params);
      reviewed = { sessionId, destination, path };
      post({ type: "review", ...answer });
    };
    const run = async (): Promise<void> => {
      const from = source.tables[table];
      if (!reviewed || !from || running) {
        return;
      }
      const { sessionId, destination, path } = reviewed;
      reviewed = undefined;
      running = true;
      try {
        const result = await this.#write(source, from.path, path.at(-1) ?? "", sample.columns, {
          sessionId,
          source: { product: source.product, columns: sample.columns },
          destination,
        });
        const done = result.error === null;
        if (done) {
          written = path;
          if (create) {
            this.#created();
          }
        }
        const message = outcome(result, path.at(-1) ?? "");
        post({ type: "done", done, message });
        if (closed) {
          void (done
            ? vscode.window.showInformationMessage(message)
            : vscode.window.showErrorMessage(message));
        }
      } finally {
        running = false;
        if (closed) {
          close();
        }
      }
    };

    panel.webview.onDidReceiveMessage(async (message: FromImport) => {
      try {
        switch (message.type) {
          case "ready":
            await open();
            break;
          case "source":
            await reread(message.table, message.header);
            break;
          case "review":
            await review(message);
            break;
          case "import":
            await run();
            break;
          case "openTable":
            this.#openTable(connection, written);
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
      // An import goes on without its page: a notification shows it, and can cancel it.
      if (!running) {
        close();
      }
    });
    panel.webview.html = webviewHtml(panel.webview, root, "import");
  }

  /** The columns of a table that can get values. */
  async #writable({ connection, path }: Destination, read: number): Promise<Column[]> {
    const sessionId = await this.#connections.session(connection.id);
    const { columns } = await sampleTable(this.#sidecar, sessionId, path, read);
    const target = await this.#sidecar.request<Target>("target", { sessionId, path });
    const left = new Set([...target.computed, target.rowid]);
    return columns.filter(({ name }) => !left.has(name));
  }

  async #write(
    source: Source,
    path: string[],
    name: string,
    columns: Column[],
    params: object,
  ): Promise<Written> {
    const queryId = randomUUID();
    const cancel = (): Promise<unknown> => this.#sidecar.request("cancel", { queryId });
    return vscode.window.withProgress(
      {
        location: vscode.ProgressLocation.Notification,
        title: `Importing into ${name}`,
        cancellable: true,
      },
      async (progress, token) => {
        const listener = token.onCancellationRequested(() => {
          cancel().catch(() => undefined);
        });
        let timer: NodeJS.Timeout | undefined;
        const nothing = { rows: 0, error: "", cancelled: true, undone: true, exact: true };
        try {
          // Without a limit.
          const table = { path, filter: "", sort: null, limit: 0, offset: 0 };
          const { sessionId } = source;
          // Documents may come in another order than in the sample, which would make other columns.
          await this.#sidecar.request("table", { sessionId, queryId, table, columns });
          if (token.isCancellationRequested) {
            // Asked before the sidecar knew the query.
            await cancel();
            return nothing;
          }
          timer = setInterval(() => {
            this.#sidecar.request<{ rows: number }>("progress", { queryId }).then(
              ({ rows }) => {
                progress.report({ message: count(rows) });
              },
              () => undefined,
            );
          }, PROGRESS_MS);
          return await this.#sidecar.request<Written>("import", { queryId, ...params });
        } catch (error) {
          if (error instanceof SidecarError && error.kind === "cancelled") {
            return nothing;
          }
          throw error;
        } finally {
          clearInterval(timer);
          listener.dispose();
        }
      },
    );
  }
}

interface Written {
  /** Those that stay in the table. */
  rows: number;
  error: string | null;
  cancelled: boolean;
  /** Nothing of a failed import stays. */
  undone: boolean;
  /** After an error: otherwise there may be more. */
  exact?: boolean;
}

/** What happened comes first, then what is in the table now. */
function outcome({ rows, error, cancelled, undone, exact }: Written, name: string): string {
  if (error === null) {
    return `Imported ${count(rows)} into ${name}.`;
  }
  let kept = "Nothing was written.";
  if (!undone && exact) {
    kept = `What was written before that stays: ${count(rows)}.`;
  } else if (!undone) {
    kept =
      rows === 0
        ? "A new, empty table or some rows may have been left: look before you import again."
        : `The rows written before that stay in the table: ${rows.toLocaleString("en-US")} at least.`;
  }
  return `${cancelled ? "Import cancelled." : error}\n${kept}`;
}
