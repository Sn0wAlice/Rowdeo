// What the extension and its webviews tell each other.

/** A type of database, as its driver describes it (`Product` in rowdeo-core). */
export interface Product {
  id: string;
  name: string;
  /** `tlsPort` is null when the server cannot do TLS. `user`: a user name is always needed. */
  address:
    { type: "server"; port: number; tlsPort: number | null; user: boolean } | { type: "file" };
  /** Otherwise nothing can keep the connection from writing. */
  readOnly: boolean;
  hint: string | null;
  capabilities: {
    explore: boolean;
    import: boolean;
    /** What a new table goes into, or null when Rowdeo cannot make one. */
    newTable: "connection" | "database" | "schema" | null;
  };
  syntax: Syntax;
}

/** How a database reads names and texts (`Syntax` in rowdeo-core). */
export interface Syntax {
  /** Goes around the names that need it, doubled inside. */
  quote: string;
  /** Without quotes, `Orders` means `orders`. */
  foldsCase: boolean;
  /** `\` escapes the next character of a text. */
  backslashEscapes: boolean;
  /** `#` starts a comment. */
  hashComments: boolean;
}

/** An entry of the tree view, as the driver describes it (`Node` in rowdeo-core). */
export interface Node {
  kind: "database" | "schema" | "table" | "view" | "materializedView" | "column";
  name: string;
  detail: string | null;
}

export interface Connection {
  id: string;
  name: string;
  /** Id of a `Product`. */
  driver: string;
  /** Path of the database when it is a file. Then the host and user are empty and the port is 0. */
  file?: string;
  host: string;
  port: number;
  user: string;
  database?: string;
  tls: "verify" | "disable";
  readOnly: boolean;
}

export interface Column {
  name: string;
  typeName: string;
}

/** What writing rows as SQL needs to know of their table (`Target` in rowdeo-core). */
export interface Target {
  name: string;
  /** Empty when nothing tells the rows apart. */
  key: string[];
  /** Columns that nobody can write. */
  computed: string[];
  /** Columns whose text can be read in two ways. */
  ambiguous: string[];
  rowid: string | null;
  beforeValues: string | null;
}

export interface CopiedRows {
  columns: Column[];
  rows: (string | null)[][];
}

/** `default`: a new row has values that only the server knows. */
export type CopyRefusal = "nothing" | "size" | "default";

/** The selected cells. `keys`: the key of each of their rows, when the table has them all. */
export type CopyRequest =
  | ({ type: "copyAs"; keys: CopiedRows | null } & CopiedRows)
  | { type: "copyRefused"; reason: CopyRefusal };

/** Rows to write as JSON, which the sidecar does. `id` comes back with the answer. */
export interface JsonRequest extends CopiedRows {
  type: "json";
  id: number;
}

export interface RowsJson {
  type: "json";
  id: number;
  /** Or why there is none. */
  text: string;
}

/** VS Code does not tell which webview the keyboard is in, which the shortcuts need. */
export interface Focus {
  type: "focus";
  focused: boolean;
}

/** `connection` is what the form holds; an empty password keeps the saved one. */
export interface FormValues {
  connection: Omit<Connection, "id">;
  password: string;
}

export type ToForm =
  | { type: "edit"; products: Product[]; connection: Connection | undefined }
  | { type: "file"; path: string }
  | { type: "result"; ok: boolean; message: string };

/** What the user chose in the import page. */
export interface ImportSettings {
  /** Of the new table. */
  name: string;
  /** The columns to write. Their type only counts in a new table. */
  columns: Column[];
  /** For each of them, the index of its values in the source. */
  from: number[];
  emptyIsNull: boolean;
}

export type ToImport =
  /** `into`: the table, or what the new one goes into. `columns`: those that can get values. */
  | { type: "open"; into: string; connection: string; create: boolean; columns: Column[] }
  | {
      type: "source";
      name: string;
      /** The sheets of a workbook, and the one below. */
      tables: string[];
      table: number;
      /** Null when it is not a CSV file. */
      header: boolean | null;
      columns: Column[];
      /** The first ones. */
      rows: (string | null)[][];
      /** Of the same columns in the new table. */
      types: string[];
    }
  | { type: "review"; sql: string; allOrNothing: boolean }
  | { type: "done"; done: boolean; message: string }
  | { type: "refused"; message: string };

export type FromImport =
  | { type: "ready" }
  | { type: "source"; table: number; header: boolean | null }
  | ({ type: "review" } & ImportSettings)
  /** What was reviewed. */
  | { type: "import" }
  | { type: "openTable" };

export type FromForm =
  { type: "ready" } | { type: "browse" } | ({ type: "save" | "test" } & FormValues);

/** Answer of the sidecar to `fetch`. */
export interface Batch {
  statement: number;
  columns: Column[] | null;
  rows: (string | null)[][];
  affected: number | null;
  statementDone: boolean;
  done: boolean;
}

export type ToResults =
  | { type: "start"; connection: string; readOnly: boolean; maxRows: number }
  | {
      type: "batch";
      statement: number;
      /** Only with the first batch of a statement. */
      columns: Column[] | null;
      /** JSON of `(string | null)[][]`: kept as text, a million rows takes far less memory. */
      rows: string;
      count: number;
      affected: number | null;
      statementDone: boolean;
      done: boolean;
    }
  | { type: "opened" }
  /** From the menu and the shortcut: the answer is a `CopyRequest`. */
  | { type: "copyAs" }
  /** The next rows of an export, please: the answer is `exportRows`. */
  | { type: "exportNext" }
  | { type: "exportEnd" }
  | RowsJson
  | { type: "error"; message: string }
  | { type: "cancelled" };

/** Names of commands. */
export interface FromWelcome {
  type: "addConnection";
}

export type FromResults =
  | { type: "ready" }
  | { type: "newQuery" }
  | { type: "fetch" }
  | { type: "cancel" }
  /** Starts an export of the rows on screen, `count` of them. */
  | { type: "export"; columns: Column[]; count: number }
  /** JSON of a batch, or null after the last one. */
  | { type: "exportRows"; rows: string | null }
  | Focus
  | JsonRequest
  | CopyRequest;

/** Which rows of the table to read; `id` comes back with the answers. */
export interface TableRequest {
  id: number;
  filter: string;
  sort: { column: string; descending: boolean } | null;
  offset: number;
}

/** Values by column name. */
export type Values = [string, string | null][];

/** `row` is the whole row as it was read: the server refuses if it changed since. */
export type Change =
  | { type: "insert"; values: Values }
  | { type: "update"; row: Values; values: Values }
  | { type: "delete"; row: Values };

/** What the table accepts on this connection. */
export interface Editing {
  insert: boolean;
  /** Empty when rows can be neither updated nor deleted. */
  key: string[];
  /** Left out of a copied row. */
  automatic: string[];
}

/** Which rows the dashboard counts. `whole`: all of them, however many. */
export interface ExploreRequest {
  id: number;
  filter: string;
  whole: boolean;
}

/** Answer of the sidecar to `explore` (`Exploration` in rowdeo-core). */
export interface Exploration {
  scope: { type: "whole" } | { type: "sample" | "first"; rows: number };
  /** Rows of the table without the filter, as the server estimates them. */
  total: number | null;
  columns: { name: string; typeName: string; measure: "number" | "time" | "value" | "other" }[];
}

/** `part`, `value`, `upper`, `count` and `filter`: rowdeo-core describes them. */
export type Part = [string, string | null, string | null, string | null, string | null];

export type TableView = "rows" | "explore";

export type ToTable =
  /** First message, and again when the user asks for another view from the tree. */
  | { type: "open"; canExplore: boolean; view: TableView }
  | { type: "exploring"; id: number; exploration: Exploration }
  /** What was found in the column at `index`, or in the whole table after the last one. */
  | { type: "explored"; id: number; index: number; parts: Part[] }
  | { type: "rows"; id: number; columns: Column[] | null; rows: string; count: number }
  /** `more`: the table may have rows after these. */
  | { type: "done"; id: number; more: boolean }
  | { type: "error"; id: number; message: string }
  /** `key` is there on a read-only connection too. */
  | { type: "editing"; id: number; readOnly: boolean; editing: Editing; key: string[] }
  | { type: "copyAs" }
  | RowsJson
  | { type: "review"; sql: string }
  /** The first `applied` changes are written; `error` says why the others are not. */
  | { type: "saved"; applied: number; error: string | null }
  /** Nothing was written. */
  | { type: "refused"; message: string };

export type FromTable =
  | { type: "ready" }
  | ({ type: "explore" } & ExploreRequest)
  | ({ type: "load" } & TableRequest)
  | { type: "cancel" }
  | { type: "pending"; count: number }
  | { type: "review"; changes: Change[] }
  /** The changes of the last review. */
  | { type: "save" }
  /** The whole table, as it is filtered and sorted. */
  | { type: "export"; filter: string; sort: TableRequest["sort"] }
  | Focus
  | JsonRequest
  | CopyRequest;
