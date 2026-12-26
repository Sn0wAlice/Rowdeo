// What a block of a document draws, from its settings and its rows. No page here.

import type { Block } from "../src/messages.ts";
import {
  covers,
  describe,
  MAX_SERIES,
  ROWS,
  suggest,
  timeOf,
  type Column,
  type Setup,
  type Shape,
} from "./chart.ts";
import type { Value } from "./edits.ts";

/** What a chart looks like: more than the shapes that the dialog of the grids offers. */
export type Look = Shape | "donut" | "calendar";

export type Drawn =
  | { type: "chart"; look: Look; setup: Setup; taken: Rows }
  | { type: "table"; names: string[]; numbers: boolean[]; rows: Value[][]; covered: string }
  | { type: "number"; text: string; name: string; covered: string }
  | { type: "error"; text: string };

interface Rows {
  columns: Column[];
  rows: Value[][];
  /** Which rows these are, in words. */
  covered: string;
}

type Settings = Pick<Block, "chart" | "x" | "y" | "order">;

/** ponytail: a page draws them all; more rows are for the results grid. */
const MAX_TABLE = 200;
const LOOKS = { donut: "pie", calendar: "lines" } as const;

export function pictureOf(
  { chart, x, y, order }: Settings,
  names: string[],
  rows: Value[][],
  complete: boolean,
): Drawn {
  const columns = describe(names, rows);
  const covered = covers({
    read: rows.length,
    of: rows.length,
    selected: false,
    complete,
    which: "",
  });
  if (chart === "table") {
    const numbers = columns.map(({ kind }) => kind === "number");
    const more = rows.length > MAX_TABLE ? ` · Only the first ${String(MAX_TABLE)} are shown` : "";
    return {
      type: "table",
      names,
      numbers,
      rows: rows.slice(0, MAX_TABLE),
      covered: covered + more,
    };
  }
  if (rows.length === 0) {
    return { type: "error", text: "The query returned no rows, so there is nothing to draw" };
  }

  const missing: string[] = [];
  const find = (name: string): number => {
    const exact = names.indexOf(name);
    const index =
      exact < 0 ? names.findIndex((one) => one.toLowerCase() === name.toLowerCase()) : exact;
    if (index < 0) {
      missing.push(name);
    }
    return index;
  };
  const findAll = (text: string): number[] => {
    // A name may hold a comma.
    const asked = names.includes(text) ? [text] : text.split(",").map((name) => name.trim());
    return [...new Set(asked.map((name) => (isRows(name) ? ROWS : find(name))))];
  };
  const isRows = (name: string): boolean => name.toLowerCase() === "rows" && !names.includes(name);

  const single = chart !== null && !["bars", "lines", "areas"].includes(chart);
  const across =
    x !== null
      ? find(x)
      : chart === "calendar"
        ? columns.findIndex(({ kind }) => kind === "time")
        : 0;
  const measures = columns.flatMap(({ kind }, i) => (kind === "number" && i !== across ? [i] : []));
  const asked = y === null ? undefined : findAll(y);
  if (missing[0] !== undefined) {
    return {
      type: "error",
      text: `There is no column called "${missing[0]}"\nThe query returns ${names.join(", ")}.`,
    };
  }

  if (chart === "number") {
    const column = asked?.[0] ?? 0;
    const text = column === ROWS ? String(rows.length) : (rows[0]?.[column] ?? "NULL");
    return {
      type: "number",
      text: column === ROWS || columns[column]?.kind === "number" ? group(text) : text,
      name: column === ROWS ? "Rows" : (names[column] ?? ""),
      covered: column === ROWS || rows.length === 1 ? covered : `The first row. ${covered}`,
    };
  }

  const taken = { columns, rows, covered };
  if (chart === null && x === null && y === null) {
    const setup = suggest(columns);
    return { type: "chart", look: setup.shape, setup: ordered(setup), taken };
  }
  const look = chart ?? "bars";
  const ys = asked ?? measures.slice(0, single ? 1 : MAX_SERIES);
  if (ys.length > (single ? 1 : MAX_SERIES)) {
    const most = single ? "one column" : `${String(MAX_SERIES)} columns at most`;
    return { type: "error", text: `This chart draws ${most}\nChange "y" in this block.` };
  }
  const wordy = ys.find((column) => column !== ROWS && columns[column]?.kind !== "number");
  if (wordy !== undefined) {
    return { type: "error", text: `The column "${names[wordy] ?? ""}" does not hold numbers` };
  }
  const kind = columns[across]?.kind;
  if (look === "points" && (kind === "text" || ys.length === 0 || ys[0] === ROWS)) {
    return {
      type: "error",
      text: "Points need two columns of numbers\nThe one across can also hold dates.",
    };
  }
  const setup = ordered({
    shape: look === "donut" || look === "calendar" ? LOOKS[look] : look,
    x: across,
    ys: ys.length > 0 ? ys : [ROWS],
    largest: kind === "text",
  });
  if (look !== "calendar") {
    return { type: "chart", look: look as Look, setup, taken };
  }
  if (kind !== "time") {
    return { type: "error", text: "A calendar needs a column of dates, such as 2024-12-31" };
  }
  // The rows of a day are added up, on the clock they were written with.
  const byDay = rows.map((row) =>
    row.map((value, i) =>
      i === across && value != null && !Number.isNaN(timeOf(value)) ? value.slice(0, 10) : value,
    ),
  );
  return { type: "chart", look, setup, taken: { ...taken, rows: byDay } };

  function ordered(from: Setup): Setup {
    return order === null ? from : { ...from, largest: order === "largest" };
  }
}

/** With commas, and every digit. */
const group = (text: string): string =>
  text.replace(
    /^([+-]?)(\d+)(?![\d]*e)/i,
    (_, sign: string, whole: string) => sign + whole.replace(/\B(?=(\d{3})+$)/g, ","),
  );
