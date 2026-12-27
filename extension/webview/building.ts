// What the query builder holds, and what each gesture does to it. No page and no SQL here: the
// driver writes the statement, and this is tested alone.

import type {
  BuilderJoin,
  BuilderTable,
  Draft,
  DraftPair,
  DraftValue,
  FilterColumn,
  Summary,
} from "../src/messages.ts";
import { choicesOf, testOf, type Answer } from "./where.ts";

export type Table = BuilderTable & { join: BuilderJoin | null };

export interface State {
  tables: Table[];
  /** What to show, in this order. Everything when empty. */
  columns: DraftValue[];
  conditions: { table: number; column: string; answer: Answer }[];
  sorts: Draft["sorts"];
  limit: number | null;
}

/** A column of a table of the query. */
export interface Spot {
  table: number;
  column: string;
}

export const SUMMARIES: Record<Summary, string> = {
  count: "Count",
  distinct: "Count distinct",
  sum: "Sum",
  average: "Average",
  smallest: "Minimum",
  largest: "Maximum",
};

const same = (a: unknown, b: unknown): boolean => JSON.stringify(a) === JSON.stringify(b);

/** What the tables are called in the statement. */
export function namesOf(tables: readonly Pick<Table, "path">[]): string[] {
  const names: string[] = [];
  for (const { path } of tables) {
    const own = path.at(-1) ?? "";
    let name = own;
    for (let n = 2; names.some((taken) => taken.toLowerCase() === name.toLowerCase()); n++) {
      name = `${own}_${String(n)}`;
    }
    names.push(name);
  }
  return names;
}

/** `orders.total`, or `total` when there is one table. */
export const spotText = ({ table, column }: Spot, names: readonly string[]): string =>
  names.length > 1 ? `${names[table] ?? ""}.${column}` : column;

export function valueText(value: DraftValue, names: readonly string[]): string {
  if (value.type === "rows") {
    return "Number of rows";
  }
  const spot = spotText(value, names);
  return value.summary ? `${SUMMARIES[value.summary]} of ${spot}` : spot;
}

/** What makes sense for a column. */
export function summariesOf(filter: FilterColumn | null): Summary[] {
  switch (filter?.measure) {
    case "number":
      return ["count", "distinct", "sum", "average", "smallest", "largest"];
    case "time":
    case "value":
      return ["count", "distinct", "smallest", "largest"];
    default:
      return ["count"];
  }
}

const plain = (table: number, column: string): DraftValue => ({
  type: "column",
  table,
  column,
  summary: null,
});

/** What the rows can be sorted by: what is shown, each once. */
export function sortable({ tables, columns }: State): DraftValue[] {
  const all =
    columns.length > 0
      ? columns
      : tables.flatMap((table, at) => table.columns.map(({ name }) => plain(at, name)));
  return all.filter((value, at) => all.findIndex((other) => same(other, value)) === at);
}

/** Without the sorts whose column is not shown any more. */
function settled(state: State): State {
  const values = sortable(state);
  const sorts = state.sorts.filter(({ value }) => values.some((other) => same(other, value)));
  return { ...state, sorts };
}

export const withColumns = (state: State, columns: DraftValue[]): State =>
  settled({ ...state, columns });

export const isShown = ({ columns }: State, { table, column }: Spot): boolean =>
  columns.some(
    (value) => value.type === "column" && value.table === table && value.column === column,
  );

/** Shows a column as it is, or takes it out, its summaries included. */
export function toggled(state: State, spot: Spot): State {
  const { table, column } = spot;
  return withColumns(
    state,
    isShown(state, spot)
      ? state.columns.filter(
          (value) => value.type === "rows" || value.table !== table || value.column !== column,
        )
      : [...state.columns, plain(table, column)],
  );
}

/** With one more pair of columns that must be equal. What was only a guess goes. */
export function linked(state: State, one: Spot, other: Spot): State {
  if (one.table === other.table) {
    return state;
  }
  const [first, last] = one.table < other.table ? [one, other] : [other, one];
  const pair = { here: last.column, to: first.table, there: first.column };
  const tables = state.tables.map((table, at) => {
    if (at !== last.table) {
      return table;
    }
    const { on, keepAll, guessed } = table.join ?? { on: [], keepAll: false, guessed: false };
    const kept = guessed ? [] : on.filter((old) => isWhole(old) && !same(old, pair));
    return { ...table, join: { on: [...kept, pair], keepAll, guessed: false } };
  });
  return { ...state, tables };
}

export const isWhole = ({ here, there }: DraftPair): boolean => here !== "" && there !== "";

/** Without a table, nor what is said of it. */
export function withoutTable(state: State, gone: number): State {
  const moved = (table: number): number => (table > gone ? table - 1 : table);
  const own = (value: DraftValue): boolean => value.type === "rows" || value.table !== gone;
  const renumbered = (value: DraftValue): DraftValue =>
    value.type === "rows" ? value : { ...value, table: moved(value.table) };
  const tables = state.tables
    .filter((_, at) => at !== gone)
    .map((table, at) => {
      if (at === 0 || !table.join) {
        return { ...table, join: null };
      }
      const on = table.join.on
        .filter(({ to }) => to !== gone)
        .map((pair) => ({ ...pair, to: moved(pair.to) }));
      return { ...table, join: { ...table.join, on } };
    });
  return settled({
    tables,
    columns: state.columns.filter(own).map(renumbered),
    conditions: state.conditions
      .filter(({ table }) => table !== gone)
      .map((condition) => ({ ...condition, table: moved(condition.table) })),
    sorts: state.sorts
      .filter(({ value }) => own(value))
      .map((sort) => ({ ...sort, value: renumbered(sort.value) })),
    limit: state.limit,
  });
}

/** The table whose join is not finished: there is no statement without it. */
export const unjoined = ({ tables }: State): number =>
  tables.findIndex(
    ({ join }, at) => at > 0 && (!join || join.on.length === 0 || !join.on.every(isWhole)),
  );

export const draftOf = ({ tables, columns, conditions, sorts, limit }: State): Draft => ({
  tables: tables.map(({ path, join }) => ({
    path,
    join: join && { keepAll: join.keepAll, on: join.on },
  })),
  columns,
  conditions: conditions.map(({ table, column, answer }) => ({
    table,
    column,
    test: testOf(answer),
  })),
  sorts,
  limit,
});

/** What a row of the result stands for, when it is not a row of the tables. */
export function groupsText({ columns }: State, names: readonly string[]): string {
  const groups = columns.filter((value) => value.type === "column" && !value.summary);
  if (groups.length === columns.length) {
    return "";
  }
  return groups.length === 0
    ? "One row for all of them."
    : `One row for each ${groups.map((value) => valueText(value, names)).join(", ")}.`;
}

/** `is between 1 and 5` */
export function answerText({ choice, first, second }: Answer): string {
  const between = (from: string, to: string): string =>
    first === "" ? `${to} ${second}` : second === "" ? `${from} ${first}` : "";
  switch (choice) {
    case "equal":
      return `is ${first === "" ? "an empty text" : first}`;
    case "different":
      return `is not ${first === "" ? "an empty text" : first}`;
    case "contains":
      return `contains ${first}`;
    case "between":
      return between("is at least", "is at most") || `is between ${first} and ${second}`;
    case "dates":
      return between("is on or after", "is on or before") || `is from ${first} to ${second}`;
    case "null":
      return "is NULL";
    case "filled":
      return "is not NULL";
    default: {
      const time = { name: "", measure: "time", equals: false, contains: false } as const;
      const label = choicesOf(time, true).find((own) => own.choice === choice)?.label ?? "";
      const text = label.toLowerCase();
      return text.startsWith("last") ? `is in the ${text}` : `is ${text}`;
    }
  }
}
