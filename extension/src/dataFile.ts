import * as vscode from "vscode";
import type { Column } from "./messages.ts";
import type { Sidecar } from "./sidecar.ts";

/** By the end of their name (`open` in rowdeo-duckdb/src/data.rs). */
const EXTENSIONS = [
  ...["csv", "tsv", "txt", "tab", "gz", "xlsx", "xlsm", "xlsb", "xls", "ods"],
  ...["parquet", "pq", "avro", "arrow", "feather", "ipc"],
];

/** A file that the sidecar has open, in a session of its own. */
export interface DataFile {
  name: string;
  sessionId: string;
  product: string;
  /** The sheets of a workbook, or the only table. */
  tables: { path: string[]; columns: Column[] }[];
  /** Whether the first line of a CSV file holds the names. Null for the others. */
  header: boolean | null;
  /** The same file, read another way. */
  reopen: (header: boolean) => Promise<DataFile>;
  close: () => Promise<unknown>;
}

/** Undefined when the user gives up. `action` is the word on the button. */
export async function pickDataFile(
  sidecar: Sidecar,
  title: string,
  action: string,
): Promise<DataFile | undefined> {
  const [file] =
    (await vscode.window.showOpenDialog({
      title,
      openLabel: action,
      filters: { "Data files": EXTENSIONS },
    })) ?? [];
  if (!file) {
    return undefined;
  }
  if (file.scheme !== "file") {
    throw new Error("Choose a file of this computer: Rowdeo cannot read this one.");
  }
  return openDataFile(sidecar, file.fsPath, file.path.split("/").at(-1) ?? "");
}

async function openDataFile(
  sidecar: Sidecar,
  file: string,
  name: string,
  header: boolean | null = null,
): Promise<DataFile> {
  interface Opened {
    sessionId: string;
    product: string;
    tables: { name: string; columns: Column[] }[];
    header: boolean | null;
  }
  const opened = await vscode.window.withProgress(
    { location: vscode.ProgressLocation.Window, title: `Reading ${name}…` },
    () => sidecar.request<Opened>("openFile", { file, header }),
  );
  const { sessionId, product } = opened;
  return {
    name,
    sessionId,
    product,
    tables: opened.tables.map((table) => ({ path: [table.name], columns: table.columns })),
    header: opened.header,
    reopen: (header) => openDataFile(sidecar, file, name, header),
    close: () => sidecar.request("disconnect", { sessionId }),
  };
}
