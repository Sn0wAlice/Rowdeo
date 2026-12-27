import * as vscode from "vscode";
import { errorMessage } from "./form.ts";
import type {
  CopiedRows,
  CopyRefusal,
  CopyRequest,
  GridCommand,
  JsonRequest,
  Language,
  PlacesRequest,
  RowPlaces,
  RowsJson,
  Target,
} from "./messages.ts";
import type { Sidecar } from "./sidecar.ts";

/** Answer of the sidecar to `format`. */
interface Formatted {
  text: string;
  formulas: number;
  nulls: number;
}

interface Choice extends vscode.QuickPickItem {
  /** `Format` in the sidecar. */
  format: string;
}

const REFUSALS: Record<CopyRefusal, string> = {
  nothing: "Select the cells to copy first.",
  size: "This is too much for the clipboard. Select fewer rows or columns.",
  default: "New rows have values that only the server knows. Save your changes first.",
};

/** Asks the last grid that had the keyboard. The menu takes the focus away. */
let last: ((command: GridCommand) => void) | undefined;

/** `ask` tells which grid it is: always the same function. */
export function setFocus(ask: (command: GridCommand) => void, focused: boolean): void {
  // A grid may say that it lost the focus after another one got it.
  if (focused || last === ask) {
    last = ask;
    void vscode.commands.executeCommand("setContext", "rowdeo.gridFocus", focused);
  }
}

export function askGrid(command: GridCommand): void {
  last?.(command);
}

const count = (number: number, noun: string): string =>
  `${number.toLocaleString("en-US")} ${noun}${number === 1 ? "" : "s"}`;

/** The same JSON as the one that is copied, for a grid to show. */
export async function rowsJson(
  sidecar: Sidecar,
  product: string,
  { type, id, columns, rows }: JsonRequest,
): Promise<RowsJson> {
  try {
    const params = { product, format: "json", target: null, columns, rows };
    return { type, id, text: (await sidecar.request<Formatted>("format", params)).text };
  } catch (error) {
    return { type, id, text: errorMessage(error) };
  }
}

/** Where the values of a row are, for its panel to draw. */
export async function rowPlaces(
  sidecar: Sidecar,
  product: string,
  { type, id, columns, row }: PlacesRequest,
): Promise<RowPlaces> {
  try {
    return { type, id, places: await sidecar.request("places", { product, columns, row }) };
  } catch (error) {
    const failed = row.flatMap((cell, column) =>
      cell === null ? [] : [{ column, error: errorMessage(error) }],
    );
    return { type, id, places: failed };
  }
}

/** `target` is undefined when the rows are not those of a table. */
function choices(
  { columns, keys }: CopiedRows & { keys: unknown },
  language: Language,
  target?: Target,
): Choice[] {
  const fixed = [...(target?.computed ?? []), target?.rowid];
  const written = columns.filter(({ name }) => !fixed.includes(name));
  const updated = written.filter(({ name }) => !target?.key.includes(name));
  const sql: Choice[] = [];
  if (written.length > 0) {
    const into = target ? "" : "Into table_name: put the name of your table instead";
    sql.push({ format: "insert", label: "INSERT", description: into });
  }
  if (target && keys && updated.length > 0) {
    const by = `Finds each row by ${target.key.join(", ")}`;
    sql.push({ format: "update", label: "UPDATE", description: by });
  }
  if (columns.length === 1) {
    sql.push({ format: "list", label: "IN list", description: "Each value once, for a WHERE" });
  }
  const separator = { format: "", label: "SQL", kind: vscode.QuickPickItemKind.Separator };
  return [
    { format: "csv", label: "CSV", description: 'NULL is an empty field, an empty text is ""' },
    { format: "json", label: "JSON" },
    { format: "markdown", label: "Markdown" },
    { format: "html", label: "HTML" },
    { format: "xml", label: "XML" },
    ...(sql.length > 0 && language === "sql" ? [separator, ...sql] : []),
  ];
}

/**
 * Asks for a format, then copies the rows. `product` is the id of the one they come from, and
 * `refocus` gives the keyboard back to the grid: VS Code would give it to the editor.
 */
export async function copyAs(
  sidecar: Sidecar,
  product: string,
  request: CopyRequest,
  refocus: () => void,
  target?: Target,
): Promise<void> {
  if (request.type === "copyRefused") {
    void vscode.window.showWarningMessage(REFUSALS[request.reason]);
    return;
  }
  const { columns, rows, keys } = request;
  const language = await sidecar.language(product);
  const size = `${count(rows.length, "row")} × ${count(columns.length, "column")}`;
  const picked = await vscode.window.showQuickPick(choices(request, language, target), {
    title: `Copy ${size} as`,
    placeHolder: "Choose a format",
  });
  refocus();
  if (!picked) {
    return;
  }
  let copied: CopiedRows = { columns, rows };
  if (picked.format === "update" && keys) {
    // The key goes first, once.
    const others = columns.flatMap(({ name }, i) => (target?.key.includes(name) ? [] : [i]));
    copied = {
      columns: [...keys.columns, ...others.flatMap((i) => columns[i] ?? [])],
      rows: rows.map((row, index) => [
        ...(keys.rows[index] ?? []),
        ...others.map((i) => row[i] ?? null),
      ]),
    };
  }
  const copy = async (format: string): Promise<Formatted> => {
    const params = { product, format, target: target ?? null, ...copied };
    const formatted = await sidecar.request<Formatted>("format", params);
    await vscode.env.clipboard.writeText(formatted.text);
    const done = `$(check) Copied ${size} as ${picked.label}`;
    vscode.window.setStatusBarMessage(done, 5000);
    return formatted;
  };
  const { formulas, nulls } = await copy(picked.format);
  if (formulas > 0) {
    const safe = "Copy a Safe Version";
    const text = `Copied as it is. A spreadsheet would run ${count(formulas, "value")} as ${formulas === 1 ? "a formula" : "formulas"}. The safe version puts an apostrophe before ${formulas === 1 ? "it" : "them"}.`;
    if ((await vscode.window.showWarningMessage(text, safe)) === safe) {
      await copy("safeCsv");
    }
  } else if (nulls > 0) {
    void vscode.window.showInformationMessage("Copied without NULL, which IN never finds.");
  }
}
