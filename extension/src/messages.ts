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
