// What the grid gives to the clipboard, and takes from it.

import type { Column, CopyRefusal, CopyRequest } from "../src/messages.ts";
import type { Value } from "./edits.ts";
import type { Area } from "./selection.ts";

/** The copy goes through memory several times. */
const MAX_CHARS = 20_000_000;

interface Cells {
  readonly columns: Column[];
  /** Set when `undefined` is a field that is not there. */
  readonly absent?: string | undefined;
  get(index: number): readonly Value[];
}

/** What tells the rows apart in the table. */
export interface Keys {
  columns: Column[];
  /** Undefined when the table does not have this row, or not with this key. */
  get(index: number): Copied | undefined;
}

type Copied = (string | null)[];

/** For what has nothing else than null for a field that is not there: copies, charts, pivot tables. */
export const orNull = (source: Pick<Cells, "absent">, row: Value[]): Value[] =>
  source.absent === undefined ? row : row.map((value) => value ?? null);

function take(
  source: Cells,
  { top, bottom, left, right }: Area,
  maxChars: number,
): Copied[] | CopyRefusal {
  const rows: Copied[] = [];
  let chars = 0;
  for (let index = top; index <= bottom; index++) {
    const row = orNull(source, source.get(index).slice(left, right + 1));
    // JSON adds quotes and a comma.
    chars += row.reduce((sum, value) => sum + (value?.length ?? 0) + 3, 0);
    if (chars > maxChars) {
      return "size";
    }
    if (!row.every((value) => value !== undefined)) {
      return "default";
    }
    rows.push(row);
  }
  return rows;
}

/** One value as it is, several as spreadsheets exchange them. */
export function plainText(
  source: Cells,
  area: Area,
  maxChars = MAX_CHARS,
): { text: string; rows: Copied[] } | CopyRefusal {
  const get = (index: number): Copied => source.get(index).map((value) => value ?? null);
  const rows = take({ columns: source.columns, get }, area, maxChars);
  if (typeof rows === "string") {
    return rows;
  }
  if (rows.length === 1 && rows[0]?.length === 1) {
    return { text: rows[0][0] ?? "", rows };
  }
  const field = (value: string | null): string =>
    value !== null && /["\t\r\n]/.test(value) ? `"${value.replaceAll('"', '""')}"` : (value ?? "");
  return { text: rows.map((row) => row.map(field).join("\t")).join("\n"), rows };
}

/** Next to the text, for a paste in another grid: tells NULL from an empty text. */
export const CELLS = "application/x-rowdeo-cells";

const isCells = (value: unknown): value is Copied[] =>
  Array.isArray(value) &&
  value.every(
    (row) => Array.isArray(row) && row.every((cell) => cell === null || typeof cell === "string"),
  );

/** The cells of `CELLS`, or those of a text cut as spreadsheets do. Empty when there is nothing. */
export function pastedCells(cells: string, text: string): Copied[] {
  try {
    const value: unknown = JSON.parse(cells);
    if (isCells(value)) {
      return value;
    }
  } catch {
    // Not from a grid.
  }
  if (!/[\t\r\n]/.test(text)) {
    return text === "" ? [] : [[text]];
  }
  const rows: Copied[] = [[]];
  // The quotes only count around a whole field.
  const field = /(?:"([^"]*(?:""[^"]*)*)"(?=[\t\r\n]|$)|([^\t\r\n]*))(\t|\r\n?|\n|$)/y;
  while (field.lastIndex < text.length) {
    const [, quoted, plain, end] = field.exec(text) ?? [];
    rows.at(-1)?.push(quoted?.replaceAll('""', '"').replaceAll("\r\n", "\n") ?? plain ?? "");
    if (end === "\t" && field.lastIndex === text.length) {
      rows.at(-1)?.push("");
    } else if (end !== "\t" && field.lastIndex < text.length) {
      rows.push([]);
    }
  }
  return rows;
}

/** The selected cells, for the extension to ask in which format. */
export function copyRequest(
  source: Cells,
  area: Area | undefined,
  keys?: Keys,
  maxChars = MAX_CHARS,
): CopyRequest {
  if (!area) {
    return { type: "copyRefused", reason: "nothing" };
  }
  const rows = take(source, area, maxChars);
  if (typeof rows === "string") {
    return { type: "copyRefused", reason: rows };
  }
  const found = keys?.columns.length ? rows.map((_, index) => keys.get(area.top + index)) : [];
  const known = found.length > 0 && found.every((row) => row !== undefined);
  return {
    type: "copyAs",
    columns: source.columns.slice(area.left, area.right + 1),
    rows,
    keys: keys && known ? { columns: keys.columns, rows: found } : null,
  };
}
