import { randomUUID } from "node:crypto";
import { homedir } from "node:os";
import * as vscode from "vscode";
import { agreeToRead } from "./billed.ts";
import type { Connections } from "./connections.ts";
import { showError } from "./form.ts";
import { prepare, type Source } from "./launch.ts";
import type { Column, Connection, TableRequest } from "./messages.ts";
import { SidecarError, type Sidecar } from "./sidecar.ts";
import type { Transactions } from "./transactions.ts";

const PROGRESS_MS = 500;

interface Choice extends vscode.QuickPickItem {
  /** `FileFormat` in the sidecar. */
  format: string;
  extension: string;
}

const CHOICES: Choice[] = [
  {
    ...{ format: "csv", extension: "csv", label: "CSV" },
    description: 'NULL is an empty field, an empty text is ""',
  },
  {
    ...{ format: "safeCsv", extension: "csv", label: "CSV for Spreadsheets" },
    description: "An apostrophe goes before what would run as a formula",
  },
  {
    ...{ format: "excel", extension: "xlsx", label: "Excel" },
    description: "Numbers of more than 15 digits stay text, or Excel would round them",
  },
  { format: "json", extension: "json", label: "JSON" },
  {
    ...{ format: "parquet", extension: "parquet", label: "Parquet" },
    description: "Columns keep a type: numbers, dates, booleans",
  },
  {
    ...{ format: "page", extension: "html", label: "Web Page" },
    description: "One file to search and sort in a browser, even offline",
  },
  { format: "markdown", extension: "md", label: "Markdown" },
  { format: "insert", extension: "sql", label: "SQL INSERT" },
];

interface Job {
  /** Id of the one that the rows come from. */
  product: string;
  /** In the title of the menu. */
  what: string;
  /** Of the file, without its extension. */
  name: string;
  /** The table that the rows come from. */
  path?: string[];
  /** Opens the query in the sidecar. */
  open: (queryId: string) => Promise<unknown>;
  /** Sends the rows, when the sidecar does not get them from a server. */
  feed?: (queryId: string) => Promise<void>;
}

export const count = (rows: number): string =>
  `${rows.toLocaleString("en-US")} row${rows === 1 ? "" : "s"}`;

/** Where the last file went. */
let folder: vscode.Uri | undefined;

export function defaultFile(name: string): vscode.Uri {
  // What no system accepts in the name of a file.
  const safe = name.replaceAll(/[\p{Cc}<>:"/\\|?*]/gu, "_");
  return vscode.Uri.joinPath(defaultFolder(), safe);
}

/** The next file is offered next to this one. */
export function rememberFolder(file: vscode.Uri): void {
  folder = vscode.Uri.joinPath(file, "..");
}

function defaultFolder(): vscode.Uri {
  const workspace = vscode.workspace.workspaceFolders?.[0]?.uri;
  return folder ?? (workspace?.scheme === "file" ? workspace : vscode.Uri.file(homedir()));
}

/** Asks for a format and a file, then writes it. The sidecar only names the file once complete. */
async function exportRows(sidecar: Sidecar, job: Job): Promise<void> {
  const language = await sidecar.language(job.product);
  const choices = CHOICES.filter(({ format }) => format !== "insert" || language === "sql");
  const picked = await vscode.window.showQuickPick(
    choices.map((choice) =>
      choice.format === "insert" && !job.path
        ? { ...choice, description: "Into table_name: put the name of your table instead" }
        : choice,
    ),
    { title: `Export ${job.what} as`, placeHolder: "Choose a format" },
  );
  if (!picked) {
    return;
  }
  // The dialog also asks before it replaces a file.
  const file = await vscode.window.showSaveDialog({
    title: `Export ${job.what}`,
    saveLabel: "Export",
    defaultUri: defaultFile(`${job.name}.${picked.extension}`),
    filters: { [picked.label]: [picked.extension] },
  });
  if (!file) {
    return;
  }
  if (file.scheme !== "file") {
    throw new Error("Choose a folder of this computer: Rowdeo cannot write there.");
  }
  rememberFolder(file);
  const fileName = file.path.split("/").at(-1) ?? "";
  const written = await vscode.window.withProgress(
    {
      location: vscode.ProgressLocation.Notification,
      title: `Exporting to ${fileName}`,
      cancellable: true,
    },
    (progress, token) => {
      const { format } = picked;
      return write(sidecar, job, { file: file.fsPath, format }, progress, token);
    },
  );
  if (!written) {
    vscode.window.setStatusBarMessage("Export cancelled: no file was written", 5000);
    return;
  }
  // Not awaited: the export is over, and this message may stay for long.
  showWritten(written, file, fileName).catch(showError);
}

/** Says that a file is written, and offers to open it. */
export async function offerFile(file: vscode.Uri, done: string, warning = ""): Promise<void> {
  const actions = ["Open", "Show in Folder"] as const;
  const answer = await (warning === ""
    ? vscode.window.showInformationMessage(done, ...actions)
    : vscode.window.showWarningMessage(`${done} ${warning}`, ...actions));
  if (answer === "Open") {
    await vscode.env.openExternal(file);
  } else if (answer === "Show in Folder") {
    await vscode.commands.executeCommand("revealFileInOS", file);
  }
}

function showWritten(
  { rows, formulas }: Written,
  file: vscode.Uri,
  fileName: string,
): Promise<void> {
  return offerFile(
    file,
    `Exported ${count(rows)} to ${fileName}.`,
    formulas > 0
      ? `A spreadsheet would run ${formulas === 1 ? "one value as a formula" : `${formulas.toLocaleString("en-US")} values as formulas`}. To open the file in one, export as CSV for Spreadsheets.`
      : "",
  );
}

interface Written {
  rows: number;
  /** Values that a spreadsheet would run. */
  formulas: number;
}

/** Undefined when the user cancelled. */
async function write(
  sidecar: Sidecar,
  job: Job,
  file: { file: string; format: string },
  progress: vscode.Progress<{ message: string }>,
  token: vscode.CancellationToken,
): Promise<Written | undefined> {
  const queryId = randomUUID();
  const cancel = (): Promise<unknown> => sidecar.request("cancel", { queryId });
  let timer: NodeJS.Timeout | undefined;
  let feedError: unknown;
  const listener = token.onCancellationRequested(() => {
    cancel().catch(() => undefined);
  });
  try {
    await job.open(queryId);
    if (token.isCancellationRequested) {
      // Asked before the sidecar knew the query.
      await cancel();
      return undefined;
    }
    timer = setInterval(() => {
      sidecar.request<{ rows: number }>("progress", { queryId }).then(
        ({ rows }) => {
          progress.report({ message: count(rows) });
        },
        () => undefined,
      );
    }, PROGRESS_MS);
    const path = job.path ?? null;
    const params = { queryId, ...file, title: job.name, path };
    const exporting = sidecar.request<Written>("export", params);
    job.feed?.(queryId).catch((error: unknown) => {
      // When the export failed, it says why itself.
      feedError = error;
      cancel().catch(() => undefined);
    });
    return await exporting;
  } catch (error) {
    if (token.isCancellationRequested) {
      return undefined;
    }
    const stopped = error instanceof SidecarError && error.kind === "cancelled";
    throw stopped && feedError !== undefined ? feedError : error;
  } finally {
    clearInterval(timer);
    listener.dispose();
  }
}

/** Every row of a table, or those of `view`. */
export async function exportTable(
  sidecar: Sidecar,
  connections: Connections,
  connection: Connection,
  path: string[],
  view: Pick<TableRequest, "filter" | "sort"> = { filter: "", sort: null },
): Promise<void> {
  const name = path.at(-1) ?? "";
  if (!(await agreeToRead(connection, `all of ${name}`))) {
    return;
  }
  await exportRows(sidecar, {
    product: connection.driver,
    what: `${view.filter.trim() === "" ? "" : "the filtered rows of "}${name}`,
    name,
    path,
    open: async (queryId) => {
      const sessionId = await connections.session(connection.id);
      // Without a limit.
      const table = { path, filter: view.filter, sort: view.sort, limit: 0, offset: 0 };
      await sidecar.request("table", { sessionId, queryId, table });
    },
  });
}

/** Runs a query whose rows go straight to a file. */
export async function exportQuery(
  sidecar: Sidecar,
  connections: Connections,
  transactions: Transactions,
  connection: Connection,
  source: Source,
): Promise<void> {
  const launch = await prepare(sidecar, connections, connection, source);
  if (!launch) {
    return;
  }
  const { sql, uri } = source;
  const { parameters } = launch;
  const manualCommit = transactions.isManual(connection);
  const wasOpen = transactions.isOpen(connection.id);
  let sent = false;
  const file = uri.scheme === "untitled" ? undefined : uri.path.split("/").at(-1);
  const exporting = exportRows(sidecar, {
    product: connection.driver,
    what: `the query on ${connection.name}`,
    name: file?.replace(/\.[^.]+$/, "") ?? "query-result",
    open: async (queryId) => {
      const sessionId = await connections.session(connection.id);
      if (manualCommit) {
        sent = true;
        transactions.started(connection);
      }
      await sidecar.request("query", { sessionId, queryId, sql, parameters, manualCommit });
    },
  });
  await exporting.finally(async () => {
    if (sent) {
      await transactions.refresh(connection);
      if (wasOpen && !transactions.isOpen(connection.id)) {
        void vscode.window.showWarningMessage(
          `The transaction on ${connection.name} ended with this export.`,
        );
      }
    }
  });
}

/** Rows that a grid holds. `next` gives them batch by batch, then null; undefined when it closed. */
export async function exportHeld(
  sidecar: Sidecar,
  product: string,
  columns: Column[],
  rows: number,
  next: () => Promise<string | null | undefined>,
  name = "query-result",
): Promise<void> {
  await exportRows(sidecar, {
    product,
    what: `${rows.toLocaleString("en-US")} loaded row${rows === 1 ? "" : "s"}`,
    name,
    open: (queryId) => sidecar.request("rows", { queryId, product, columns }),
    feed: async (queryId) => {
      for (let done = false; !done;) {
        const batch = await next();
        if (batch === undefined) {
          throw new Error("The results were closed before the export ended.");
        }
        done = batch === null;
        const rows = JSON.parse(batch ?? "[]") as unknown;
        await sidecar.request("push", { queryId, rows, done });
      }
    },
  });
}
