// What the extension and its webviews tell each other.

export interface Connection {
  id: string;
  name: string;
  driver: string;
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

/** `connection` is what the form holds; an empty password keeps the saved one. */
export interface FormValues {
  connection: Omit<Connection, "id">;
  password: string;
}

export type ToForm =
  | { type: "edit"; connection: Connection | undefined }
  | { type: "result"; ok: boolean; message: string };

export type FromForm = { type: "ready" } | ({ type: "save" | "test" } & FormValues);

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
  | { type: "error"; message: string }
  | { type: "cancelled" };

export type FromResults = { type: "ready" } | { type: "fetch" } | { type: "cancel" };

/** Which rows of the table to read; `id` comes back with the answers. */
export interface TableRequest {
  id: number;
  filter: string;
  sort: { column: string; descending: boolean } | null;
  offset: number;
}

export type ToTable =
  | { type: "rows"; id: number; columns: Column[] | null; rows: string; count: number }
  /** `more`: the table may have rows after these. */
  | { type: "done"; id: number; more: boolean }
  | { type: "error"; id: number; message: string };

export type FromTable = ({ type: "load" } & TableRequest) | { type: "cancel" };
