// What a pivot table holds, from rows as the server wrote them. No page here: this is tested alone.

import {
  instantOf,
  isKey,
  MAX_SERIES,
  ROWS,
  timeOf,
  type Column,
  type Kind,
  type Setup,
} from "./chart.ts";
import type { Value } from "./edits.ts";
import { add, compare, divide, exact, trim, write, type Exact } from "./exact.ts";

export type Zone = "rows" | "columns" | "values";
export type How = "sum" | "average" | "min" | "max" | "count" | "distinct";
export type By = "value" | "day" | "month" | "year";

export const HOWS: Record<How, string> = {
  sum: "Sum",
  average: "Average",
  min: "Smallest",
  max: "Largest",
  count: "Count",
  distinct: "Different values",
};

/** A column in a zone. `how` is for values, `by` for the others. */
export interface Field {
  column: number;
  how: How;
  by: By;
}

export interface Pivot extends Record<Zone, Field[]> {
  largest: boolean;
}

/** A line or a column of the table: one value for each field that groups. */
export interface Head {
  keys: Value[];
}

export interface Table {
  rows: Head[];
  columns: Head[];
  names: string[];
  /** One text per value; undefined where there is nothing. `undefined` as a head: the total. */
  cell: (row: Head | undefined, column: Head | undefined, value: number) => string | undefined;
  /** Texts among numbers, NaN and infinity: nothing can add them. */
  skipped: number;
}

/** What makes sense for a kind of column. */
export function howsOf(kind: Kind): How[] {
  return kind === "number"
    ? ["sum", "average", "min", "max", "count", "distinct"]
    : kind === "time"
      ? ["count", "distinct", "min", "max"]
      : ["count", "distinct"];
}

export function fieldOf(columns: Column[], column: number): Field {
  const found = columns[column];
  const how = !found ? "count" : isKey(found) ? "distinct" : (howsOf(found.kind)[0] ?? "count");
  // A line for each second would say nothing.
  const by = found?.kind === "time" && found.distinct > 30 ? "month" : "value";
  return { column, how, by };
}

export const nameOf = (columns: Column[], { column }: Field): string =>
  column === ROWS ? "Number of rows" : (columns[column]?.name ?? "");

/** "Sum of amount". */
export function measureOf(columns: Column[], field: Field): string {
  const words = {
    sum: "Sum of",
    average: "Average",
    min: "Smallest",
    max: "Largest",
    count: "Count of",
    distinct: "Different",
  };
  const name = nameOf(columns, field);
  return field.column === ROWS ? name : `${words[field.how]} ${name}`;
}

/** The table that is most likely to say something. */
export function firstPivot(columns: Column[]): Pivot {
  const all = columns.map((_, i) => i);
  const few = (most: number) => (i: number) =>
    columns[i]?.kind === "text" && columns[i].distinct > 1 && columns[i].distinct <= most;
  const time = all.find((i) => columns[i]?.kind === "time" && columns[i].distinct > 1);
  const row = all.find(few(30)) ?? time;
  const across = all.find((i) => i !== row && few(12)(i));
  const measure = columns.findIndex((column) => column.kind === "number" && !isKey(column));
  const fields = (column?: number): Field[] =>
    column === undefined ? [] : [fieldOf(columns, column)];
  return {
    rows: fields(row),
    columns: fields(across),
    values: fields(measure < 0 ? ROWS : measure),
    largest: false,
  };
}

/** The place of a field once moved. It groups the rows once only, but can be a value too. */
export function place(
  pivot: Pivot,
  field: Field,
  to: Zone | undefined,
  at = Infinity,
  from?: Zone,
): Pivot {
  // Rows can only be counted.
  if (field.column === ROWS && to !== undefined && to !== "values") {
    return pivot;
  }
  const next: Pivot = { ...pivot };
  let index = at;
  for (const zone of ["rows", "columns", "values"] as const) {
    next[zone] = pivot[zone].filter((other, i) => {
      const leaves =
        other === field ||
        (zone !== "values" && to !== "values" && to !== undefined && other.column === field.column);
      if (leaves && zone === to && from === zone && i < at) {
        index--;
      }
      return !leaves;
    });
  }
  if (to !== undefined) {
    next[to] = next[to].toSpliced(index, 0, field);
  }
  return next;
}

/** Everything a cell may be asked for. */
interface Heap {
  rows: number;
  filled: number;
  numbers: number;
  total: Exact;
  low: string | undefined;
  high: string | undefined;
  different: Set<string>;
}

const newHeap = (): Heap => ({
  ...{ rows: 0, filled: 0, numbers: 0, total: { digits: 0n, scale: 0 } },
  ...{ low: undefined, high: undefined, different: new Set() },
});

/** 1.0 and 1.00 are one number. */
function plain(text: string, kind: Kind | undefined): string {
  const number = kind === "number" ? exact(text) : undefined;
  return number ? write(trim(number)) : text;
}

const LENGTHS = { day: 10, month: 7, year: 4 };

function groupOf(value: Value, by: By): Value {
  return typeof value !== "string" || by === "value" || Number.isNaN(timeOf(value))
    ? value
    : value.slice(0, LENGTHS[by]);
}

const words = new Intl.Collator("en-US", { numeric: true });

/** Numbers and times in their own order, then other texts, then NULL, then what the server will choose. */
export function byValue(a: Value, b: Value, kind: Kind | undefined): number {
  if (typeof a !== "string" || typeof b !== "string") {
    const last = (value: Value): number => (value === null ? 1 : value === undefined ? 2 : 0);
    return last(a) - last(b);
  }
  if (kind === "number") {
    const [one, other] = [exact(a), exact(b)];
    if (one && other) {
      return compare(one, other);
    }
    if (one || other) {
      return one ? -1 : 1;
    }
  } else if (kind === "time") {
    const difference = instantOf(a) - instantOf(b);
    if (difference) {
      return difference;
    }
  }
  return words.compare(a, b) || (a < b ? -1 : a > b ? 1 : 0);
}

function textOf({ how }: Field, heap: Heap): string | undefined {
  switch (how) {
    case "count":
      return String(heap.filled);
    case "distinct":
      return String(heap.different.size);
    case "sum":
      return heap.numbers > 0 ? write(heap.total) : undefined;
    case "average":
      return heap.numbers > 0 ? write(divide(heap.total, heap.numbers)) : undefined;
    case "min":
      return heap.low;
    case "max":
      return heap.high;
  }
}

export function tableOf(
  columns: Column[],
  rows: readonly (readonly Value[])[],
  pivot: Pivot,
): Table {
  const { values, largest } = pivot;
  let skipped = 0;
  const measured = ({ column, how }: Field): boolean =>
    how !== "count" && how !== "distinct" && columns[column]?.kind === "number";

  function put(heap: Heap, { column, how }: Field, value: Value, number: Exact | undefined): void {
    heap.rows++;
    if (typeof value !== "string") {
      return;
    }
    heap.filled++;
    const kind = columns[column]?.kind;
    if (how === "distinct") {
      heap.different.add(plain(value, kind));
    } else if (how === "sum" || how === "average") {
      if (number) {
        heap.numbers++;
        heap.total = add(heap.total, number);
      }
    } else if (how !== "count" && (number ?? kind === "time")) {
      if (heap.low === undefined || byValue(value, heap.low, kind) < 0) {
        heap.low = value;
      }
      if (heap.high === undefined || byValue(value, heap.high, kind) > 0) {
        heap.high = value;
      }
    }
  }

  /** The groups of one side, by the text that names them. */
  function side(fields: Field[]) {
    const heads = new Map<string, Head>();
    return {
      heads,
      of(row: readonly Value[]): Head {
        const keys = fields.map(({ column, by }) => groupOf(row[column], by));
        // Not a plain join: a value can hold any character.
        const name = JSON.stringify(
          keys.map((key, i) =>
            typeof key === "string"
              ? plain(key, columns[fields[i]?.column ?? 0]?.kind)
              : key === null
                ? null
                : 0,
          ),
        );
        let head = heads.get(name);
        if (!head) {
          head = { keys };
          heads.set(name, head);
        }
        return head;
      },
      sorted: (): Head[] =>
        [...heads.values()].sort((a, b) => {
          for (const [i, { column }] of fields.entries()) {
            const order = byValue(a.keys[i], b.keys[i], columns[column]?.kind);
            if (order !== 0) {
              return order;
            }
          }
          return 0;
        }),
    };
  }

  const [down, across] = [side(pivot.rows), side(pivot.columns)];
  // Totals read the rows again, not the cells: an average of averages would be wrong.
  const cells = new Map<Head | undefined, Map<Head | undefined, Heap[]>>();
  const heapsAt = (row: Head | undefined, column: Head | undefined): Heap[] => {
    let line = cells.get(row);
    if (!line) {
      cells.set(row, (line = new Map<Head | undefined, Heap[]>()));
    }
    let heaps = line.get(column);
    if (!heaps) {
      line.set(column, (heaps = values.map(newHeap)));
    }
    return heaps;
  };
  for (const row of rows) {
    const [line, column] = [down.of(row), across.of(row)];
    const places = [
      heapsAt(line, column),
      heapsAt(line, undefined),
      heapsAt(undefined, column),
      heapsAt(undefined, undefined),
    ];
    values.forEach((field, i) => {
      const value = field.column === ROWS ? "" : (row[field.column] ?? null);
      const wanted = measured(field) && typeof value === "string";
      const number = wanted ? exact(value) : undefined;
      // Once, even for the sum and the average of one column.
      if (
        wanted &&
        !number &&
        values.findIndex((one) => measured(one) && one.column === field.column) === i
      ) {
        skipped++;
      }
      for (const heaps of places) {
        const heap = heaps[i];
        if (heap) {
          put(heap, field, value, number);
        }
      }
    });
  }

  const cell: Table["cell"] = (row, column, value) => {
    const [field, heap] = [values[value], cells.get(row)?.get(column)?.[value]];
    return field && heap && textOf(field, heap);
  };
  const lines = down.sorted();
  if (largest) {
    const field = values[0];
    const kind =
      field?.how === "min" || field?.how === "max" ? columns[field.column]?.kind : "number";
    const sizes = new Map(lines.map((line) => [line, cell(line, undefined, 0) ?? null]));
    // Those with nothing stay at the end.
    const size = (line: Head): Value => sizes.get(line) ?? null;
    lines.sort((a, b) =>
      size(a) === null || size(b) === null
        ? byValue(size(a), size(b), kind)
        : byValue(size(b), size(a), kind),
    );
  }
  return {
    rows: lines,
    columns: across.sorted(),
    names: values.map((field) => measureOf(columns, field)),
    cell,
    skipped,
  };
}

export const labelOf = (value: Value): string =>
  value === undefined ? "DEFAULT" : value === null ? "NULL" : value === "" ? "(empty text)" : value;
export const headOf = ({ keys }: Head): string => keys.map(labelOf).join(" · ");

/** The table as rows that a chart can draw, without its totals: they would dwarf the rest. */
export function toChart(
  columns: Column[],
  pivot: Pivot,
  table: Table,
): { names: string[]; rows: Value[][]; setup: Setup } {
  const [first] = pivot.rows;
  const series = table.columns.flatMap((head) =>
    table.names.map((name, value) => ({
      name: [headOf(head), ...(table.names.length > 1 || !head.keys.length ? [name] : [])]
        .filter((text) => text !== "")
        .join(" · "),
      head,
      value,
    })),
  );
  const seen = new Map<Value, number>();
  const rows = table.rows.map((row) => {
    // One column keeps its values, so that times and numbers have their axis.
    let label = row.keys.length === 1 ? row.keys[0] : headOf(row) || "Total";
    if (label === undefined && columns[first?.column ?? 0]?.kind === "text") {
      // A chart leaves out what it has no value for; an axis has no place for it.
      label = labelOf(label);
    }
    const times = (seen.get(label) ?? 0) + 1;
    seen.set(label, times);
    if (times > 1) {
      // Two of the same name would be added up.
      label = `${labelOf(label)} (${String(times)})`;
    }
    return [label, ...series.map(({ head, value }) => table.cell(row, head, value) ?? null)];
  });
  const time = pivot.rows.length === 1 && columns[first?.column ?? 0]?.kind === "time";
  return {
    names: [
      pivot.rows.map((field) => nameOf(columns, field)).join(" · "),
      ...series.map(({ name }) => name),
    ],
    rows,
    setup: {
      shape: time ? "lines" : "bars",
      x: 0,
      // One measure: two would seldom have the same scale.
      ys: series.flatMap(({ value }, i) => (value === 0 ? [i + 1] : [])).slice(0, MAX_SERIES),
      largest: pivot.largest,
    },
  };
}
