import { randomUUID } from "node:crypto";
import * as vscode from "vscode";
import { agreeToRead } from "./billed.ts";
import type { Connections } from "./connections.ts";
import { pickDataFile, type DataFile } from "./dataFile.ts";
import { confirmWrites } from "./documents.ts";
import { errorMessage } from "./form.ts";
import { isQuery } from "./languages.ts";
import { askParameters, type Launch } from "./launch.ts";
import type { Batch, Column, Connection, Node, RowSource, Target } from "./messages.ts";
import { pickTable, sampleTable } from "./pick.ts";
import type { Sidecar } from "./sidecar.ts";

const PROGRESS_MS = 500;

export interface TableSource {
  connection: Connection;
  path: string[];
  kind: Node["kind"];
}

/** It runs again each time its rows are read. */
export interface QuerySource {
  connection: Connection;
  sql: string;
  name: string;
  /** Asked once for the page. */
  parameters?: Launch["parameters"];
}

export interface FileSource {
  file: DataFile;
  /** The sheet, by its index. */
  table: number;
}

/** Where a page that reads several tables takes its rows from. */
export type Source = TableSource | QuerySource | FileSource;

export interface Services {
  extensionUri: vscode.Uri;
  sidecar: Sidecar;
  connections: Connections;
}

export function nameOf(source: Source): string {
  if ("file" in source) {
    const { name, tables } = source.file;
    return tables.length > 1 ? `${name} › ${tables[source.table]?.path.at(-1) ?? ""}` : name;
  }
  return "path" in source ? source.path.join(".") : source.name;
}

/** Asks for sources, and reads them. */
export class Sources {
  readonly #services: Services;
  readonly #connectionOf: (uri: vscode.Uri) => Connection | undefined;

  constructor(services: Services, connectionOf: (uri: vscode.Uri) => Connection | undefined) {
    this.#services = services;
    this.#connectionOf = connectionOf;
  }

  /** A table or an open SQL file, but `except`. */
  async pick(title: string, except?: Source): Promise<TableSource | QuerySource | undefined> {
    const picked = await this.#pick(title, false, except);
    return picked && !("file" in picked) ? picked : undefined;
  }

  /** A data file too. */
  pickAny(title: string): Promise<Source | undefined> {
    return this.#pick(title, true);
  }

  async #pick(title: string, files: boolean, except?: Source): Promise<Source | undefined> {
    const { extensionUri, sidecar, connections } = this.#services;
    const queries = this.#queries().filter(
      ({ sql, connection }) =>
        !(
          except &&
          "sql" in except &&
          except.sql.trim() === sql.trim() &&
          except.connection.id === connection.id
        ),
    );
    interface Item extends vscode.QuickPickItem {
      choose: () => Promise<Source | undefined>;
    }
    const items: Item[] = [
      {
        label: "A Table…",
        description: "Of any connection",
        choose: () => pickTable(extensionUri, sidecar, connections, title),
      },
    ];
    if (files) {
      items.push({
        label: "A File…",
        description: "CSV, Excel, Parquet, Avro or Arrow",
        choose: () => this.#pickFile(title),
      });
    }
    for (const query of queries) {
      items.push({
        label: query.name,
        description: `Query on ${query.connection.name}`,
        choose: () => Promise.resolve(query),
      });
    }
    const placeHolder =
      queries.length > 0
        ? `Choose a table${files ? ", a file" : ""}, or an open query file`
        : "To use a query, open its file and choose its connection first";
    const picked = await vscode.window.showQuickPick(items, { title, placeHolder });
    return picked?.choose();
  }

  async #pickFile(title: string): Promise<FileSource | undefined> {
    const file = await pickDataFile(this.#services.sidecar, "Choose a file to read", "Open");
    if (!file) {
      return undefined;
    }
    let table = 0;
    if (file.tables.length !== 1) {
      const sheets = file.tables.map(({ path }, table) => ({ label: path.at(-1) ?? "", table }));
      const placeHolder = "Choose a sheet";
      const sheet = await vscode.window.showQuickPick(sheets, { title, placeHolder });
      if (!sheet) {
        file.close().catch(() => undefined);
        return undefined;
      }
      ({ table } = sheet);
    }
    return { file, table };
  }

  /** The open query files that have a connection. */
  #queries(): QuerySource[] {
    return vscode.workspace.textDocuments.flatMap((document) => {
      const connection = this.#connectionOf(document.uri);
      const sql = document.getText();
      if (!isQuery(document) || document.isClosed || !connection || !sql.trim()) {
        return [];
      }
      return [{ connection, sql, name: document.uri.path.split("/").at(-1) ?? "Query" }];
    });
  }

  /** Asks all that must be known before queries run. False when the user gives up. */
  async prepare(sources: Source[]): Promise<boolean> {
    const { sidecar, connections } = this.#services;
    for (const source of sources) {
      if ("path" in source && !(await agreeToRead(source.connection, `all of ${nameOf(source)}`))) {
        return false;
      }
    }
    const queries = sources.filter((source) => "sql" in source);
    const writing = [];
    for (const { connection, sql } of queries) {
      if (await this.#canWrite(connection)) {
        writing.push({ name: connection.name, sql });
      }
    }
    if (writing.length > 0 && !(await confirmWrites(writing))) {
      return false;
    }
    for (const [id, own] of Map.groupBy(queries, ({ connection }) => connection.id)) {
      try {
        const [first] = own;
        const gap =
          !first || (await this.#canWrite(first.connection)) ? null : await connections.gap(id);
        const writing = own.map(({ connection: { name }, sql }) => ({ name, sql }));
        if (gap && !(await confirmWrites(writing, gap))) {
          return false;
        }
      } catch (error) {
        void vscode.window.showErrorMessage(`Rowdeo: ${errorMessage(error)}`);
        return false;
      }
    }
    for (const source of queries) {
      const { connection, sql } = source;
      const parameters = await askParameters(sidecar, connections, connection, sql);
      if (!parameters) {
        return false;
      }
      source.parameters = parameters;
    }
    return true;
  }

  /** Nothing can keep a query from writing there. */
  async #canWrite({ driver }: Connection): Promise<boolean> {
    const products = await this.#services.connections.products();
    return products.find(({ id }) => id === driver)?.readOnly !== true;
  }

  /** A query runs where the server refuses writes, even on a read-write connection. */
  async #withSession<T>(source: Source, use: (sessionId: string) => Promise<T>): Promise<T> {
    const { sidecar, connections } = this.#services;
    if ("file" in source) {
      return use(source.file.sessionId);
    }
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

  async describe(source: Source): Promise<RowSource> {
    const name = nameOf(source);
    if ("file" in source) {
      const columns = source.file.tables[source.table]?.columns ?? [];
      return { name, connection: "File", readOnly: true, columns, key: [] };
    }
    const { name: connection, readOnly } = source.connection;
    return this.#withSession(source, async (sessionId) => {
      if ("sql" in source) {
        const columns = await this.#columns(sessionId, source);
        return { name, connection, readOnly, columns, key: [] };
      }
      const { sidecar } = this.#services;
      const { path } = source;
      const sample = await sampleTable(sidecar, sessionId, path, 1);
      const target = await sidecar.request<Target>("target", { sessionId, path });
      const columns = sample.columns.filter(({ name }) => name !== target.rowid);
      const has = (name: string): boolean => columns.some((column) => column.name === name);
      return { name, connection, readOnly, columns, key: target.key.every(has) ? target.key : [] };
    });
  }

  /** Of the result of a query, which is stopped after its first row. */
  async #columns(sessionId: string, { sql, parameters }: QuerySource): Promise<Column[]> {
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
          throw new Error("This query returns no rows.");
        }
      }
    } finally {
      sidecar.request("cancel", { queryId }).catch(() => undefined);
    }
  }

  /**
   * Opens every source, for `use` to read them by their query ids. `progress` gets the rows read
   * so far. Undefined when `signal` stops it before `use`.
   */
  async read<T>(
    sources: Source[],
    signal: AbortSignal,
    progress: (rows: number[]) => void,
    use: (queryIds: string[]) => Promise<T>,
  ): Promise<T | undefined> {
    const { sidecar } = this.#services;
    const queryIds = sources.map(() => randomUUID());
    const cancel = (): void => {
      for (const queryId of queryIds) {
        sidecar.request("cancel", { queryId }).catch(() => undefined);
      }
    };
    const open = async (sessions: string[]): Promise<T | undefined> => {
      const next = sources[sessions.length];
      if (next) {
        return this.#withSession(next, (sessionId) => open([...sessions, sessionId]));
      }
      await Promise.all(
        sources.map((source, at) => this.#open(source, sessions[at] ?? "", queryIds[at] ?? "")),
      );
      return signal.aborted ? undefined : use(queryIds);
    };
    signal.addEventListener("abort", cancel);
    const timer = setInterval(() => {
      const rows = queryIds.map((queryId) =>
        sidecar.request<{ rows: number }>("progress", { queryId }).then(({ rows }) => rows),
      );
      Promise.all(rows).then(progress, () => undefined);
    }, PROGRESS_MS);
    try {
      return await open([]);
    } finally {
      clearInterval(timer);
      signal.removeEventListener("abort", cancel);
      // What nobody read, after an error or a cancellation that came before the queries.
      cancel();
    }
  }

  #open(source: Source, sessionId: string, queryId: string): Promise<unknown> {
    const { sidecar } = this.#services;
    if ("sql" in source) {
      const { sql, parameters } = source;
      return sidecar.request("query", { sessionId, queryId, sql, parameters });
    }
    const path = "file" in source ? source.file.tables[source.table]?.path : source.path;
    // Without a limit.
    const table = { path, filter: "", sort: null, limit: 0, offset: 0 };
    return sidecar.request("table", { sessionId, queryId, table });
  }
}
