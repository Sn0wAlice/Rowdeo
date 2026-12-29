// What the extension and its webviews tell each other.

import type { Token } from "marked";
import type { ButtonName } from "./buttons.ts";

/** A type of database, as its driver describes it (`Product` in rowdeo-core). */
export interface Product {
  id: string;
  name: string;
  /**
   * `tlsPort` is null when the server cannot do TLS. `user`: a user name is always needed.
   * `account`: of a service that the driver finds alone, with a token.
   */
  address:
    | { type: "server"; port: number; tlsPort: number | null; user: boolean }
    | { type: "file" }
    | { type: "account" };
  /** Otherwise nothing can keep the connection from writing. */
  readOnly: boolean;
  hint: string | null;
  capabilities: {
    /**
     * The first level of the tree is databases, and a connection can start in any of them. A query
     * can name what is in the others when they are `together`. Null when there is only one.
     */
    databases: "apart" | "together" | null;
    /** It says how it would run a statement, and with `measure`, how it did. */
    explain: boolean;
    measure: boolean;
    /** It may run the functions of a statement to plan it, and they may write. */
    planningRuns: boolean;
    explore: boolean;
    search: boolean;
    builder: boolean;
    /** It takes the values of another query, in `IN (:ids)`. */
    lists: boolean;
    import: boolean;
    listen: boolean;
    backup: boolean;
    /** A backup can be brought back. */
    restore: boolean;
    /** What a new table goes into, or null when Rowdeo cannot make one. */
    newTable: "connection" | "database" | "schema" | null;
    /** A transaction can stay open while the user thinks. */
    transactions: boolean;
    /** The kinds of nodes that accept each action. */
    actions: Record<Action["type"], Node["kind"][]>;
    /** The indexes can be checked, in what `newTable` says. */
    indexes: boolean;
    /** The tables of migration tools can be read, in what `newTable` says. */
    migrations: boolean;
    /** Rowdeo can show what the server does now. */
    activity: boolean;
    /** Which accounts and rights Rowdeo can change, or null when it does not show them. */
    access: Access | null;
    /** Two of what `newTable` says can be compared, table by table. */
    structure: boolean;
    /** What the form of a table offers, or null when Rowdeo cannot change the tables. */
    editor: TableEditor | null;
    /** What holds the tables that `diagram` reads. */
    diagram: "connection" | "database" | "schema" | null;
    /** What holds the procedures and functions, and whether Rowdeo can replace them. */
    routines: { within: "connection" | "database" | "schema"; edit: boolean } | null;
  };
  syntax: Syntax;
  /** The DNS records that list the servers of a host. Null when a connection has only one. */
  service: string | null;
  /** What the addresses of its servers start with, before `://`. */
  schemes: string[];
}

/** Those of the charts of VS Code: every theme has them. */
export const COLOURS = ["red", "orange", "yellow", "green", "blue", "purple"] as const;
export type Colour = (typeof COLOURS)[number];

/** `mongodb`: as in its shell. */
export type Language = "sql" | "mongodb";

/** How a database reads names and texts (`Syntax` in rowdeo-core). */
export interface Syntax {
  /** What queries and filters are written in. */
  language: Language;
  /** Goes around the names that need it, doubled inside. For `[`, that is `]`. */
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
  kind:
    | "database"
    | "schema"
    | "table"
    | "view"
    | "materializedView"
    | "column"
    | "procedure"
    | "function";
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
  /** Empty for an account too. Its id is then the user, if the token is not enough. */
  host: string;
  port: number;
  user: string;
  database?: string;
  tls: "verify" | "disable";
  readOnly: boolean;
  /** To know it at a glance. Never the only thing that says something. */
  colour?: Colour;
  /** Only for a product with a `service`. The host is then a list, or a name when `srv`. */
  cluster?: Cluster;
}

export interface Cluster {
  /** The DNS says which servers the host stands for. */
  srv: boolean;
  replicaSet: string;
  authDatabase: string;
  /** Path of a file with a certificate and its key. */
  certificate: string;
}

/** An address that the user pasted, cut by the driver. */
export interface Pasted extends Cluster {
  user: string;
  password: string;
  host: string;
  port: number | null;
  database: string;
  notes: string[];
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

/** A link of a table with another one (`Relation` in rowdeo-core). */
export interface Relation {
  path: string[];
  /** The other table refers to this one. */
  incoming: boolean;
  /** Nothing declares it: the user always sees that. */
  guessed: boolean;
  /** Of this table, then of the other one, in the same order. */
  columns: string[];
  others: string[];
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

/** The user wants to go to one of these. */
export interface ColumnRequest {
  type: "goToColumn";
  columns: Column[];
  current: number | null;
}

export interface GoToColumn {
  type: "goToColumn";
  column: number;
}

/** The buttons that the user does not want. */
export interface GridButtons {
  type: "buttons";
  hidden: ButtonName[];
}

/** What a grid is asked for from the keyboard or from its menu. */
export type GridCommand =
  | "copyAs"
  | "askColumn"
  /** Only for the table tab, whose menu says when they are possible. */
  | "setNull"
  | "duplicateRow"
  | "deleteRow"
  | "filterByValue";

/** What a row has to draw on a map, which its driver reads. `id` comes back with the answer. */
export interface PlacesRequest {
  type: "places";
  id: number;
  columns: Column[];
  row: (string | null)[];
}

export interface RowPlaces {
  type: "places";
  id: number;
  /** One per column whose type holds places. Its value has neither when it is NULL. */
  places: { column: number; place?: Place; error?: string }[];
}

/** Longitude or x, then latitude or y. */
export type Point = [number, number];

export interface Place {
  /** In WKT. */
  text: string;
  /** A polygon has one line for its outside, then one for each hole. */
  shapes: { kind: "point" | "line" | "polygon"; lines: Point[][] }[];
  degrees: boolean;
  /** On a globe, where a line may cross the 180th meridian. */
  round: boolean;
  system: string | null;
  /** It has heights or measures too, which are not here. */
  more: boolean;
}

/**
 * How a column is shown. `currency:` goes before a code, such as EUR. As a `fraction`, 0.25 is 25%;
 * as a `percent`, 25 is.
 */
export type Format =
  `currency:${string}` | "fraction" | "percent" | "json" | "link" | "uuid" | "hex";

export interface FormatChoice {
  format: Format;
  /** What a value of the column becomes. */
  example: string;
}

/** Asks how to show a column. The answer is `Formatted`, unless the user changes their mind. */
export interface FormatRequest {
  type: "format";
  column: string;
  choices: FormatChoice[];
  current: Format | null;
}

/** Null: as it is. */
export interface Formatted {
  type: "formatted";
  format: Format | null;
}

/** Where a value or a document leads. Anyone may have written it: the user is asked first. */
export interface OpenLink {
  type: "openLink";
  url: string;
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
  | { type: "file"; field: "file" | "certificate"; path: string }
  | { type: "address"; address: Pasted }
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
  | {
      type: "open";
      into: string;
      connection: string;
      language: Language;
      create: boolean;
      columns: Column[];
    }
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
      /** Of the same columns in a new table, or in documents. */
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

/** A table, a file or the result of a query, for a page that reads several ones. */
export interface RowSource {
  name: string;
  connection: string;
  readOnly: boolean;
  columns: Column[];
  /** Names of columns. Empty when nothing tells the rows apart. */
  key: string[];
}

export interface ComparedSide extends RowSource {
  /** What Rowdeo can do to make it like the other side: `script` is SQL that runs elsewhere. */
  sync: "write" | "script" | null;
}

export type SideName = "left" | "right";

/** Two columns with the same data, by their index. `key`: they tell which rows are the same. */
export interface ColumnPair {
  left: number;
  right: number;
  key: boolean;
}

export interface DifferenceCounts {
  onlyLeft: number;
  onlyRight: number;
  changed: number;
  same: number;
}

export type DifferenceKind = Exclude<keyof DifferenceCounts, "same">;

/** A row as it is on each side. `changed`: the pairs that are not the same, by their index. */
export interface Difference {
  left: (string | null)[] | null;
  right: (string | null)[] | null;
  changed: number[];
}

/** Which side to make like the other one, and how. */
export interface SyncSettings {
  to: SideName;
  insert: boolean;
  update: boolean;
  delete: boolean;
}

/** The changes of a sync. */
export interface SyncCounts {
  inserts: number;
  updates: number;
  deletes: number;
  /** Rows that only differ where the server computes the values. */
  computed: number;
  /** Too many for one time. */
  remaining: number;
}

export type ToCompare =
  | { type: "open"; left: ComparedSide; right: ComparedSide }
  /** Rows read so far. */
  | { type: "progress"; left: number; right: number }
  | ({ type: "found" } & DifferenceCounts)
  /** After the ones that the page has. Values may be cut. */
  | { type: "differences"; kind: DifferenceKind; rows: Difference[] }
  /** `write`: the SQL can run from here. */
  | ({ type: "review"; sql: string; write: boolean; allOrNothing: boolean } & SyncCounts)
  | { type: "written"; ok: boolean; message: string }
  | { type: "cancelled" }
  | { type: "refused"; message: string };

export type FromCompare =
  | { type: "ready" }
  | { type: "compare"; pairs: ColumnPair[] }
  | { type: "cancel" }
  | { type: "differences"; kind: DifferenceKind; offset: number }
  | ({ type: "review" } & SyncSettings)
  /** What was reviewed: run it, or open it in an editor. */
  | { type: "write" | "script" };

export interface CombinedSource extends RowSource {
  /** Whether the first line of a CSV file holds the names. Null for the others. */
  header: boolean | null;
}

/** Which rows of a join stay when the other source has none for them. */
export type Keep = "matched" | "left" | "right" | "all";

/** How rows go together, as the sidecar takes it. Columns are given by their index. */
export type Combination =
  | {
      type: "join";
      keep: Keep;
      /** Columns that are the same in the rows that go together. */
      on: { left: number; right: number }[];
      columns: { name: string; source: number; column: number }[];
    }
  | {
      type: "stack";
      /** `from`: the column of each source, or null when it has none. */
      columns: { name: string; from: (number | null)[] }[];
      distinct: boolean;
      /** Name of a column that says which source a row comes from. */
      origin: string | null;
    };

export type ToCombine =
  | { type: "sources"; sources: CombinedSource[] }
  /** Rows read so far, by source. */
  | { type: "progress"; rows: number[] }
  /** The rows are in the results view. */
  | { type: "done" }
  | { type: "cancelled" }
  | { type: "refused"; message: string };

export type FromCombine =
  | { type: "ready" }
  | { type: "add" }
  | { type: "remove"; source: number }
  | { type: "header"; source: number; header: boolean }
  | { type: "combine"; how: Combination }
  | { type: "cancel" };

/** What to show or to sort by (`Value` in rowdeo-core). */
export type DraftValue =
  { type: "rows" } | { type: "column"; table: number; column: string; summary: Summary | null };

export type Summary = "count" | "distinct" | "sum" | "average" | "smallest" | "largest";

/** Columns that must be equal: `here` in the joined table, `there` in the one of index `to`. */
export interface DraftPair {
  here: string;
  to: number;
  there: string;
}

/** What the query builder asks for (`Draft` in rowdeo-core). */
export interface Draft {
  tables: { path: string[]; join: { keepAll: boolean; on: DraftPair[] } | null }[];
  columns: DraftValue[];
  conditions: { table: number; column: string; test: Test }[];
  sorts: { value: DraftValue; descending: boolean }[];
  limit: number | null;
}

export interface Composed {
  sql: string;
  notes: string[];
}

export interface BuilderTable {
  path: string[];
  /** `filter` is null when nothing can be asked of the column. */
  columns: (Column & { filter: FilterColumn | null })[];
  days: boolean;
}

export interface BuilderJoin {
  on: DraftPair[];
  /** Also the rows that match nothing in the new table. */
  keepAll: boolean;
  /** Nothing declares it: the user always sees that. */
  guessed: boolean;
}

export type ToBuilder =
  | { type: "open"; connection: string; readOnly: boolean }
  | { type: "table"; table: BuilderTable; join: BuilderJoin | null }
  /** The user chose no table. */
  | { type: "kept" }
  | ({ type: "composed"; id: number } & Composed)
  | { type: "refused"; id: number; message: string }
  | { type: "filter"; id: number; filter: string | null; error: string }
  | { type: "failed"; message: string };

export type FromBuilder =
  | { type: "ready" }
  | { type: "add"; paths: string[][] }
  | { type: "compose"; id: number; draft: Draft }
  | { type: "filter"; id: number; path: string[]; column: string; test: Test }
  | { type: "run" | "edit"; draft: Draft };

/** What a backup would be (`Contents` in rowdeo-core). */
export interface Contents {
  holds: string[];
  leavesOut: string[];
  bytes: number;
  /** The program that does the work, when it is not Rowdeo. */
  tool: string | null;
  /** Each part of the backup to restore, in the words of the tool. */
  entries: string[];
  /** What restoring could do, that the user must accept first. For a backup, why it may have holes. */
  warning: string | null;
  /** What happens on the server meanwhile, and what the file is good for. */
  notes: string[];
  /** How the names of such files end, when a tool writes them. */
  extension: string | null;
}

/** What was read in the new file, or database. `damage` when the database has some. */
export interface Copied {
  holds: string[];
  bytes: number;
  damage: string | null;
  /** What the tool said, though it succeeded. */
  notes: string | null;
}

export type ToBackup =
  /** `place` is the file, or the server. */
  | { type: "job"; mode: "backup" | "restore"; onServer: boolean; name: string; place: string }
  | { type: "review"; contents: Contents }
  /** The user chose no name. */
  | { type: "ready" }
  /** `bytes` when nobody knows how many there will be. */
  | { type: "progress"; percent: number; bytes: number }
  | { type: "done"; to: string; copied: Copied }
  /** The restored database is in the connections. */
  | { type: "added"; name: string; readOnly: boolean }
  | { type: "cancelled" }
  | { type: "refused"; message: string };

export type FromBackup = { type: "ready" | "copy" | "cancel" | "reveal" | "add" };

export type FromForm =
  | { type: "ready" }
  | { type: "browse"; field: "file" | "certificate" }
  /** It may hold a password. */
  | { type: "address"; driver: string; text: string }
  | ({ type: "save" | "test" } & FormValues);

/** Answer of the sidecar to `fetch`. */
export interface Batch {
  statement: number;
  columns: Column[] | null;
  rows: (string | null)[][];
  /** The cells, by row and column, of the fields that a document does not have: not even null. */
  missing: [number, number][];
  affected: number | null;
  statementDone: boolean;
  done: boolean;
  /** With auto-commit off: the statement ended the transaction, and does not say so. */
  transactionEnded: boolean;
}

/** A statement of what the user runs, as it is before it runs. */
export interface Statement {
  /** Of the file, from 1. */
  line: number;
  /** Its start, on one line. */
  text: string;
  /** What it does to every row of a table, since nothing says which ones, or to a whole collection. */
  warning: "UPDATE" | "DELETE" | "updateMany" | "deleteMany" | "$out" | "$merge" | null;
  /** The rows it affects mean something, even when there are none. */
  counts: boolean;
}

export type ToResults =
  | {
      type: "start";
      connection: string;
      colour: Colour | null;
      readOnly: boolean;
      maxRows: number;
      /** A query gave the rows: it can run again. */
      compares: boolean;
    }
  /** What will run, once the user has answered every question. */
  | { type: "script"; statements: Statement[] }
  | {
      type: "batch";
      statement: number;
      /** Only with the first batch of a statement. */
      columns: Column[] | null;
      /** JSON of `(string | null)[][]`: kept as text, a million rows takes far less memory. */
      rows: string;
      missing: Batch["missing"];
      count: number;
      affected: number | null;
      statementDone: boolean;
      done: boolean;
    }
  | { type: "opened" }
  /** From the menu and the shortcut: the answer is a `CopyRequest`. */
  | { type: GridCommand }
  | GoToColumn
  | GridButtons
  /** The next rows of an export, please: the answer is `exportRows`. */
  | { type: "exportNext" }
  | { type: "exportEnd" }
  | Formatted
  | RowsJson
  | RowPlaces
  /** `line`: of the file, when the server says where the mistake is. */
  | { type: "error"; message: string; line: number | null }
  | { type: "cancelled" };

/** Names of commands. */
export interface FromWelcome {
  type: "addConnection";
}

export type FromResults =
  | { type: "ready" }
  | { type: "newQuery" }
  | ColumnRequest
  | { type: "chooseButtons" }
  | { type: "fetch" }
  | { type: "cancel" }
  /** Shows a line of the file that ran. */
  | { type: "goTo"; line: number }
  /** The query of these rows with another one, or with a table. */
  | { type: "compare" }
  /** Starts an export of the rows on screen, `count` of them. */
  | { type: "export"; columns: Column[]; count: number }
  /** JSON of a batch, or null after the last one. */
  | { type: "exportRows"; rows: string | null }
  | Focus
  | FormatRequest
  | OpenLink
  | JsonRequest
  | PlacesRequest
  | CopyRequest;

/** Which rows of the table to read; `id` comes back with the answers. */
export interface TableRequest {
  id: number;
  filter: string;
  sort: { column: string; descending: boolean } | null;
  offset: number;
  /** Of the first page, for the next ones. */
  columns: Column[];
  /** As many rows as before, to put changes back on them. */
  limit?: number;
}

/** Changes that are not saved, and what finds their rows again. Only ever kept in memory. */
export interface Unsaved {
  filter: string;
  sort: TableRequest["sort"];
  /** How many rows were loaded. */
  rows: number;
  changes: Change[];
}

/** Values by column name. A field that a document does not have is not there. */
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
  /** After an error, nothing of a list of changes stays. */
  allOrNothing: boolean;
  /** The only types of columns whose values can be changed. Empty when they all can. */
  types: string[];
}

/** Which rows the dashboard counts. `whole`: all of them, however many. */
export interface ExploreRequest {
  id: number;
  filter: string;
  whole: boolean;
}

/** Answer of the sidecar to `explore` (`Exploration` in rowdeo-core). */
export interface Exploration {
  /** `among`: the filter was only applied to the first rows. */
  scope: { type: "whole" } | { type: "sample" | "first" | "among"; rows: number };
  /** Rows of the table without the filter, as the server estimates them. */
  total: number | null;
  columns: { name: string; typeName: string; measure: "number" | "time" | "value" | "other" }[];
}

/** `part`, `value`, `upper`, `count` and `filter`: rowdeo-core describes them. */
export type Part = [string, string | null, string | null, string | null, string | null];

/** What a column can be filtered by (`Subject` in rowdeo-core). */
export interface FilterColumn {
  name: string;
  measure: Exploration["columns"][number]["measure"];
  /** `=` finds the rows that show a value. */
  equals: boolean;
  contains: boolean;
}

/** What the rows must have in a column (`Test` in rowdeo-core). */
export type Test =
  | { type: "equal" | "different"; value: string }
  | { type: "contains"; text: string }
  /** Both ends are included. */
  | { type: "between"; from: string | null; to: string | null }
  /** Days as `2024-02-29`. */
  | { type: "period"; from: string | null; before: string | null }
  /** Counted from today: -1 is yesterday. */
  | { type: "days"; from: number; before: number }
  | { type: "null" | "filled" };

export type TableView = "rows" | "explore";

export type ToTable =
  /** First message, and again when the user asks for another view from the tree. */
  | {
      type: "open";
      canExplore: boolean;
      language: Language;
      view: TableView;
      filter: string | null;
      /** Where the table is: the connection, then what holds it. */
      place: string;
      table: string;
      address: string;
      colour: Colour | null;
      /** To put back, after the tab was closed. */
      unsaved: Unsaved | null;
    }
  | { type: "exploring"; id: number; exploration: Exploration }
  /** What was found in the column at `index`, or in the whole table after the last one. */
  | { type: "explored"; id: number; index: number; parts: Part[] }
  | {
      type: "rows";
      id: number;
      columns: Column[] | null;
      rows: string;
      missing: Batch["missing"];
      count: number;
    }
  /** `more`: the table may have rows after these. */
  | { type: "done"; id: number; more: boolean }
  | { type: "error"; id: number; message: string }
  /** `key` is there on a read-only connection too. */
  | {
      type: "editing";
      id: number;
      readOnly: boolean;
      /** `read-only`, `read-write`, or what is in between. */
      mode: { label: string; reason?: string };
      editing: Editing;
      key: string[];
    }
  /** How many rows match the filter, or why nobody knows. */
  | { type: "counted"; id: number; rows: string | null; error: string }
  | { type: GridCommand }
  /** Whether the next table takes the place of this one. */
  | { type: "preview"; on: boolean }
  | GoToColumn
  | GridButtons
  | RowsJson
  | RowPlaces
  /** The links of the table at `path`, the one of the tab. */
  | { type: "relations"; path: string[]; relations: Relation[] }
  /** `days`: they can be counted from today. */
  | { type: "filters"; columns: FilterColumn[]; days: boolean }
  /** The condition asked for by a `filter`, or why there is none. */
  | { type: "filtered"; id: number; filter: string | null; error: string }
  /** Whether there are filters saved for this table. */
  | { type: "savedFilters"; some: boolean }
  | Formatted
  /** Those kept for this table, by column. */
  | { type: "formats"; formats: Record<string, Format> }
  /** The one that the user chose. */
  | { type: "useFilter"; filter: string }
  | { type: "review"; sql: string }
  /** The first `applied` changes are written; `error` says why the others are not. */
  | { type: "saved"; applied: number; error: string | null }
  /** Nothing was written. */
  | { type: "refused"; message: string };

export type FromTable =
  | { type: "ready" }
  | ({ type: "explore" } & ExploreRequest)
  | ({ type: "load" } & TableRequest)
  | ColumnRequest
  | { type: "chooseButtons" }
  /** The tab of a preview stays. */
  | { type: "keep" }
  | { type: "cancel" }
  /** `unsaved` is null when there is nothing to lose. */
  | { type: "pending"; unsaved: Unsaved | null }
  /** `id` is the one of the request that read the first rows. */
  | { type: "count"; id: number; filter: string }
  | { type: "stopCount" }
  /** To the rows of another table, from a cell or from the whole row. */
  | { type: "follow"; columns: Column[]; row: (string | null)[]; column: string | null }
  | { type: "filter"; id: number; column: string; test: Test }
  /** To choose a saved filter, or to save the one in the field. */
  | { type: "savedFilters"; filter: string }
  | { type: "review"; columns: Column[]; changes: Change[] }
  /** The changes of the last review. */
  | { type: "save" }
  /** The whole table, as it is filtered and sorted. */
  | { type: "export"; filter: string; sort: TableRequest["sort"] }
  | Focus
  | FormatRequest
  | OpenLink
  | JsonRequest
  | PlacesRequest
  | CopyRequest;

/** What a block of a document can draw. */
export type Picture =
  "bars" | "lines" | "areas" | "pie" | "donut" | "points" | "calendar" | "number" | "table";

/** `ids = failed.customer_id`: the values of a column, for `IN (:ids)`. */
export interface Link {
  parameter: string;
  /** Name of the block that gives them. */
  from: string;
  column: string;
}

/** A `rowdeo` block of a document, as it is written. */
export interface Block {
  /** The same for the same query on the same connection. */
  key: string;
  connection: string;
  sql: string;
  title: string;
  /** Without one, Rowdeo chooses. */
  chart: Picture | null;
  /** Names of columns. */
  x: string | null;
  y: string | null;
  order: "largest" | "rows" | null;
  /** What the other blocks call it. */
  name: string | null;
  links: Link[];
  /** The blocks that run before it, in this order, by their place in the document. */
  first: number[];
  /** What is wrong in the text of the block. */
  error: string | null;
}

/** What a block returned the last time it ran, without its rows. */
export interface Answer {
  id: string;
  connection: string;
  /** Milliseconds. */
  at: number;
  /** False when there were more rows than a document reads. */
  complete: boolean;
  /** The values that its query looked for. */
  note?: string;
}

export interface BlockState extends Block {
  /** Nothing keeps its connection from writing. */
  writes: boolean;
  /** Why it cannot run now, whatever its text. */
  refusal: string | null;
  running: "now" | "waiting" | null;
  /** How its last run ended, when it did not give rows. `quiet`: cancelled, or nothing to do. */
  failure: { quiet: boolean; message: string } | null;
  /**
   * `changed`: the query is not the one that gave these rows. `old`: a block that gave it values
   * ran again since.
   */
  answer: (Answer & { changed: boolean; old: boolean }) | null;
}

export type ToDocument =
  /** In `content`, a block is a token of type `rowdeo` with its index in `blocks`. */
  | { type: "document"; content: Token[]; blocks: BlockState[]; error: string | null }
  /** Once for each answer, before the first document that refers to it. */
  | { type: "rows"; id: string; columns: string[]; rows: (string | null)[][] };

/** Blocks go by their key: what runs is what the user was looking at. */
export type FromDocument =
  | { type: "ready" }
  | { type: "run"; keys: string[] }
  | { type: "cancel"; keys: string[] }
  | OpenLink
  | { type: "clear" };

export type ToLive =
  | { type: "open"; connection: string; database: string }
  /** The server confirmed it: from here on, no message is lost in silence. */
  | { type: "listening" }
  /** `columns` comes with the first messages of each listening. */
  | { type: "heard"; columns: Column[] | null; rows: (string | null)[][] }
  | { type: "ended"; message: string }
  | { type: GridCommand };

export type FromLive =
  | { type: "ready" }
  | { type: "listen"; channels: string[] }
  | { type: "stop" }
  | { type: "focus"; focused: boolean }
  | { type: "openLink"; url: string }
  | { type: "export"; columns: Column[]; rows: (string | null)[][] }
  | CopyRequest;

/** How the server runs a statement (`Plan` in rowdeo-core). */
export interface Plan {
  /** The statement ran, and the times are real. */
  measured: boolean;
  /** When measured, the server did not do what the statement itself writes. */
  writesLeftOut: boolean;
  /** What the shares are of, or null when the server gives nothing to compare the steps with. */
  weight: "cost" | "time" | null;
  /** Empty when the answer has none: `text` is all there is. */
  steps: PlanStep[];
  facts: [string, string][];
  /** All that the server sent. */
  text: string;
}

export interface PlanStep {
  name: string;
  target: string | null;
  /** Rows each time it runs, as guessed then as counted. */
  estimated: number | null;
  rows: number | null;
  loops: number | null;
  cost: number | null;
  /** Milliseconds, without the steps below, all its runs together. */
  time: number | null;
  /** From 0 to 1. */
  share: number | null;
  heaviest: boolean;
  reads: PlanReads | null;
  facts: [string, string][];
  steps: PlanStep[];
}

/** How a step reads a table, with the names of the server (`Reads` in rowdeo-core). */
export interface PlanReads {
  table: string;
  how: { type: "table" | "wholeIndex" | "index" } | { type: "part"; of: string };
  index: string | null;
}

/** A plan as its tab shows it. */
export interface PlanTab {
  connection: string;
  sql: string;
  /** When it was made, for the user. */
  time: string;
  plan: Plan;
}

/** Two plans of the same database product, the older one on the left. */
export interface PlanPair {
  product: string;
  left: PlanTab;
  right: PlanTab;
  sameConnection: boolean;
  /** Of the parameters. */
  sameValues: boolean;
}

export type ToPlans = { type: "plans" } & PlanPair;
export type FromPlans = { type: "ready" };

export type ToPlan =
  /** Whether there is another plan to compare this one with. */
  | { type: "others"; some: boolean; product: string }
  | { type: "explaining"; product: string; connection: string; sql: string; measure: boolean }
  | { type: "plan"; plan: Plan; canMeasure: boolean }
  | { type: "failed"; message: string }
  | { type: "cancelled" };

export type FromPlan =
  { type: "ready" } | { type: "cancel" } | { type: "measure" } | { type: "compare" };

/** The tables of a schema and their links (`Diagram` in rowdeo-core). */
export interface Diagram {
  tables: DiagramTable[];
  links: DiagramLink[];
  /** Nothing declares the columns: they are those of the first documents. */
  sampled: boolean;
  /** Tables whose columns could not be read. */
  unread: string[];
}

export interface DiagramTable {
  path: string[];
  columns: DiagramField[];
  /** In another schema: only the columns of its links are here. */
  outside: boolean;
}

export interface DiagramField {
  name: string;
  typeName: string;
  /** In the primary key. */
  key: boolean;
}

/** `from` and `to` are places in the tables. */
export interface DiagramLink {
  from: number;
  columns: string[];
  to: number;
  others: string[];
  guessed: boolean;
}

export type DiagramFormat = "pdf" | "png" | "page";

export type ToDiagram =
  | { type: "reading" }
  | { type: "diagram"; title: string; connection: string; language: Language; diagram: Diagram }
  | { type: "failed"; message: string }
  /** The file is chosen: only its content is missing. */
  | { type: "draw"; format: DiagramFormat };

export type FromDiagram =
  | { type: "ready" }
  | { type: "refresh" }
  | { type: "openTable"; path: string[] }
  | { type: "export" }
  /** `reduced`: the size of a picture that had to be smaller, from 0 to 1. */
  | { type: "drawn"; content: Uint8Array; reduced: number | null }
  | { type: "undrawn"; message: string };

/** What can be done to a whole table or view (`Action` in rowdeo-core). */
export type Action = { type: "rename"; name: string } | { type: "empty" } | { type: "drop" };

/** What the user reviews. Both `sql` and `state` go back with `act`, which refuses if they changed. */
export interface ActionReview {
  sql: string;
  notes: string[];
  state: string;
}

export type PartKind = "primary" | "unique" | "foreign" | "check" | "index";

/** `Editor` in rowdeo-core. */
export interface TableEditor {
  /** Tables have declared columns. */
  columns: boolean;
  /** A column says whether it accepts NULL. Otherwise its type does. */
  nullable: boolean;
  /** The server can number the rows in a new column. */
  automatic: boolean;
  /** And start or stop doing it in a column that exists. */
  automaticLater: boolean;
  /** The parts of a new table, then those that can change later. */
  create: PartKind[];
  alter: PartKind[];
  uniqueIndex: boolean;
  descending: boolean;
  /** Empty when there is no choice. */
  methods: string[];
  rules: string[];
  types: string[];
}

/** `Field` in rowdeo-core. Types and default values are SQL. */
export interface DesignColumn {
  name: string;
  typeName: string;
  nullable: boolean;
  default: string | null;
  automatic: boolean;
  /** SQL that makes it from other columns: it can only be renamed or dropped. */
  computed: string | null;
  /** SQL of what else it has, which stays as it is. */
  other: string | null;
}

/** A key, a check or an index (`Part` in rowdeo-core). Only the fields of its kind are used. */
export interface DesignPart {
  kind: PartKind;
  name: string;
  columns: { name: string; descending: boolean }[];
  unique: boolean;
  method: string;
  /** The table that a foreign key refers to, and its columns. */
  to: string[];
  others: string[];
  onDelete: string;
  onUpdate: string;
  expression: string;
  /** Its SQL, when it has what the form does not show: it can only stay or go. */
  fixed: string | null;
}

export interface Design {
  columns: DesignColumn[];
  parts: DesignPart[];
}

/** `was`: its place in the `Design` that the form was filled with, or null when it is new. */
export interface DesignDraft {
  columns: ({ was: number | null } & DesignColumn)[];
  parts: ({ was: number | null } & DesignPart)[];
}

/** What the user reviews. The statements go back with `reshape`, which refuses if they changed. */
export interface DesignReview {
  statements: string[];
  notes: string[];
  /** What the table will not hold any more. */
  lost: string[];
  allOrNothing: boolean;
}

export interface Reshaped {
  /** The first statements, done for good. */
  applied: number;
  error: string | null;
  /** The connection was: nobody knows what became of the last statement. */
  lost: boolean;
}

/** What to do about an index (`Fix` in rowdeo-core). */
export type IndexFix =
  { type: "drop"; name: string } | { type: "add"; name: string; columns: string[] };

/** `Counters` in rowdeo-core. Dates are the server's. */
export type IndexCounters =
  { type: "known"; since: string | null; notes: string[] } | { type: "unknown"; reason: string };

/** `Finding` in rowdeo-core. */
export interface IndexFinding {
  why:
    | { type: "repeats"; other: string; columns: string[] }
    | { type: "unused" }
    /** `index`: a free name for one. */
    | { type: "key"; index: string };
  /** Of the table. */
  path: string[];
  /** Of the index or the foreign key. Empty when the database does not say it. */
  name: string;
  columns: string[];
  /** In bytes. */
  size: number | null;
  uses: number | null;
  since: string | null;
  last: string | null;
}

export interface IndexCheck {
  indexes: number;
  /** Those without a counter, though others have one. */
  uncounted: number;
  /** A foreign key can be without an index here. */
  keys: boolean;
  findings: IndexFinding[];
  counters: IndexCounters;
}

export type ToIndexes =
  | { type: "checking" }
  | {
      type: "checked";
      connection: string;
      path: string[];
      language: Language;
      writable: boolean;
      checked: IndexCheck;
    }
  | { type: "failed"; message: string }
  /** `finding`: its place among them. */
  | { type: "sql"; finding: number; statements: string[]; notes: string[] }
  | { type: "noSql"; finding: number; message: string };

export type FromIndexes =
  { type: "ready" } | { type: "again" } | { type: "sql" | "review"; finding: number };

/** `State` in rowdeo-core, which says what each one is. */
export type MigrationState =
  | "applied"
  | "unchecked"
  | "pending"
  | "again"
  | "failed"
  | "unfinished"
  | "changed"
  | "missing"
  | "skipped"
  | "covered"
  | "rolledBack"
  | "undone"
  | "deleted";

export interface Migration {
  state: MigrationState;
  version: string | null;
  name: string;
  /** The whole path of its file. */
  file: string | null;
  at: string | null;
  /** What the tool kept of the error. */
  log: string | null;
}

/** What one tool did in one place (`History` in rowdeo-core). */
export interface MigrationHistory {
  tool: "flyway" | "prisma" | "rails";
  table: string;
  /** How many files it was compared with. Null without a folder. */
  files: number | null;
  migrations: Migration[];
  error: string | null;
}

export type ToMigrations =
  | { type: "reading" }
  | {
      type: "read";
      connection: string;
      path: string[];
      histories: MigrationHistory[];
      /** Where the files of each table are, by its name. */
      folders: Record<string, string[]>;
      /** How many folders look right, for the tables without one. */
      several: Record<string, number>;
    }
  | { type: "failed"; message: string };

/** `history` and `migration`: their places in what was read. */
export type FromMigrations =
  | { type: "ready" }
  | { type: "again" }
  | { type: "choose"; history: number }
  | { type: "open"; history: number; migration: number };

export type ActivityEnd = "statement" | "session";

/** A session of the server, or a statement where it only lists those (`Running` in rowdeo-core). */
export interface ActivitySession {
  id: string;
  began: string;
  user: string | null;
  database: string | null;
  application: string | null;
  client: string | null;
  /** `open`: it does nothing, and keeps the locks of its transaction. */
  state: "running" | "open" | "idle" | "hidden";
  /** In this state. */
  seconds: number | null;
  transaction: number | null;
  waits: string | null;
  /** The last one when it does not run. */
  statement: string | null;
  ends: ActivityEnd[];
}

export interface ActivityFigure {
  name: string;
  value: number;
  limit: number | null;
  /** A total only goes up. */
  unit: "count" | "bytes" | "percent" | "seconds" | "total" | "totalBytes";
}

export interface ActivityLink {
  name: string;
  state: string | null;
  seconds: number | null;
  bytes: number | null;
  problem: string | null;
}

/** What a server does now (`Activity` in rowdeo-core). */
export interface Activity {
  sessions: ActivitySession[];
  /** Null where the server does not say who waits for whom. */
  locks: { waiting: string; by: string[]; on: string | null; mode: string | null }[] | null;
  figures: ActivityFigure[];
  replication: { role: string; links: ActivityLink[] } | null;
  notes: string[];
}

/** `Heaviest` in rowdeo-core. */
export interface Heaviest {
  statements: HeavyStatement[];
  /** In one sentence, what the counters cover. */
  covers: string;
  notes: string[];
}

/** All the runs of one statement. `seconds` is their sum, and so are the rows. */
export interface HeavyStatement {
  statement: string;
  user: string | null;
  database: string | null;
  runs: number;
  seconds: number;
  slowest: number | null;
  read: number | null;
  returned: number | null;
}

export interface EndReview {
  session: ActivitySession;
  sql: string;
  notes: string[];
  /** Given back as it is. */
  seen: unknown;
}

export type ToActivity =
  | { type: "reading" }
  | {
      type: "read";
      connection: string;
      language: Language;
      writable: boolean;
      /** Seconds between two readings, 0 when the user asks each time. */
      every: number;
      activity: Activity;
    }
  | { type: "failed"; message: string }
  | { type: "heaviest"; heaviest: Heaviest }
  | { type: "heaviestFailed"; message: string };

export type FromActivity =
  | { type: "ready" }
  | { type: "again" }
  | { type: "every"; seconds: number }
  | { type: "heaviest" }
  | { type: "end"; id: string; end: ActivityEnd };

/** `login`: opens the whole server, where a user only belongs to one database. */
export type AccountKind = "user" | "role" | "login" | "serverRole" | "everyone";

export interface Who {
  kind: AccountKind;
  name: string;
  /** The second half of a name: where it connects from (MySQL), its database (MongoDB). */
  place: string | null;
}

/** What can be made and given (`Access` in rowdeo-core). */
export interface Access {
  makers: {
    kind: AccountKind;
    password: "none" | "optional" | "required";
    /** What to ask for the place, and its usual value. */
    place: [string, string] | null;
  }[];
  scopes: {
    name: string;
    label: string;
    /** Empty for the whole server. */
    at: Node["kind"][];
    to: AccountKind[];
    privileges: string[];
  }[];
  /** A role can be made active at each connection. */
  wakes: boolean;
}

export interface Account {
  who: Who;
  facts: string[];
  /** `asleep`: the role does nothing until it is active. */
  roles: { role: Who; asleep: boolean; detail: string | null }[];
  /** Why it cannot be changed here. */
  fixed: string | null;
  /** This connection uses it. */
  me: boolean;
}

export interface Accounts {
  accounts: Account[];
  notes: string[];
}

/** What was given to one account on one thing. */
export interface Right {
  privileges: string[];
  on: string;
  /** The scope that can take it back, or null when Rowdeo cannot. */
  scope: string | null;
  path: string[];
  grantable: boolean;
  denied: boolean;
}

export interface Rights {
  rights: Right[];
  notes: string[];
}

export type AccessChange =
  | { type: "create"; who: Who; password: string | null }
  | { type: "drop"; who: Who }
  | { type: "password"; who: Who; password: string }
  | { type: "join" | "leave" | "wake"; who: Who; role: Who }
  | { type: "grant" | "revoke"; who: Who; scope: string; path: string[]; privileges: string[] };

export interface AccessReview {
  sql: string;
  notes: string[];
  /** The statement has a password, hidden in `sql`. */
  hides: boolean;
  /** Given back as it is. */
  state: string;
}

export type ToAccess =
  | { type: "reading" }
  | {
      type: "read";
      connection: string;
      writable: boolean;
      access: Access;
      accounts: Accounts;
    }
  | { type: "rights"; who: Who; rights: Rights }
  | { type: "noRights"; who: Who; message: string }
  | { type: "failed"; message: string };

/** What the page asks for. The extension asks the user for the rest. */
export type FromAccess =
  | { type: "ready" }
  | { type: "again" }
  | { type: "rights"; who: Who }
  | { type: "create" }
  | { type: "drop" | "password" | "join" | "grant"; who: Who }
  | { type: "leave" | "wake"; who: Who; role: Who }
  | { type: "revoke"; who: Who; right: Right };

/** A form already filled, for the table as it was in `state`. */
export type DesignStart =
  IndexFix | { type: "draft"; name: string; draft: DesignDraft; state: string };

/** `Difference` in rowdeo-core. The source is the side to follow, and each text is null where it
 * is not there. */
export interface StructureDifference {
  what: "column" | "options" | PartKind;
  name: string;
  source: string | null;
  target: string | null;
  /** Why Rowdeo does not write the SQL. */
  reason: string | null;
}

/** `Gap` in rowdeo-core. */
export interface StructureGap {
  differences: StructureDifference[];
  /** Why the whole table cannot be made, when it is not there. */
  reason: string | null;
  refers: string[][];
  state: [string, string];
}

/** `Aligned` in rowdeo-core. */
export interface Aligned extends DesignReview {
  draft: DesignDraft;
  /** What the new table will not have. */
  leftOut: string[];
  refers: string[][];
}

/** A table that is not the same on both sides. */
export interface UnlikeTable {
  name: string;
  /** The target does not have it. */
  missing: boolean;
  differences: StructureDifference[];
  /** Why it could not be compared, or cannot be made. */
  reason: string | null;
}

/** A table of the page, by its place, and the differences to bring, by theirs. */
export interface Wanted {
  table: number;
  chosen: number[];
}

export type ToStructure =
  | { type: "comparing"; done: number; total: number }
  | {
      type: "compared";
      /** Connection and path of each side. */
      source: string[];
      target: string[];
      language: Language;
      writable: boolean;
      tables: UnlikeTable[];
      /** How many are the same. */
      same: number;
      /** Those that only the target has. */
      extra: string[];
    }
  | { type: "failed"; message: string }
  /** `turn`: that of the question. */
  | {
      type: "sql";
      table: number;
      turn: number;
      statements: string[];
      notes: string[];
      lost: string[];
    }
  | { type: "noSql"; table: number; turn: number; message: string }
  /** The script is open, or could not be. */
  | { type: "script"; message: string; failed: boolean };

export type FromStructure =
  | { type: "ready" }
  | { type: "again" }
  | { type: "swap" }
  | ({ type: "sql"; turn: number } & Wanted)
  | ({ type: "review"; turn: number } & Wanted)
  | { type: "script"; wanted: Wanted[] };

export type ToDesign =
  | {
      type: "open";
      connection: string;
      language: Language;
      editor: TableEditor;
      create: boolean;
      /** Of the table, or of what will hold the new one. */
      path: string[];
      design: Design;
      /** A change to begin with, to review at once. */
      start: DesignStart | null;
      /** What just happened, if anything did. */
      message: { text: string; failed: boolean } | null;
    }
  /** The table that a foreign key will refer to. */
  | { type: "picked"; part: number; path: string[] }
  | { type: "columns"; path: string[]; names: string[] }
  | ({ type: "review" } & DesignReview)
  | { type: "refused"; message: string };

export type FromDesign =
  | { type: "ready" }
  /** Throws away what was changed. */
  | { type: "reload" }
  /** `part`: its key in the form. */
  | { type: "pick"; part: number }
  | { type: "columns"; path: string[] }
  | { type: "review"; name: string; draft: DesignDraft }
  | { type: "apply" }
  | { type: "openTable" };
