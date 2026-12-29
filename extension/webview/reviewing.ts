// What a review says above its SQL: each value that changes, before and after. No page here: this is
// tested alone.

import type { Change } from "../src/messages.ts";

/** More than this is for the SQL to show. */
const MOST = 200;
const LONGEST = 200;

/** Undefined: the document does not have this field. */
export type Shown = string | null | undefined;

export interface Compared {
  /** Which row it is: `id 3`. */
  row: string;
  column: string;
  before: Shown;
  after: Shown;
}

/** The updated values, in the order of the SQL. `more`: how many are left out. */
export function compared(
  changes: readonly Change[],
  key: readonly string[],
): { values: Compared[]; more: number } {
  const all = changes.flatMap((change) => {
    if (change.type !== "update") {
      return [];
    }
    const before = new Map(change.row);
    const row = key.map((name) => `${name} ${before.get(name) ?? "NULL"}`).join(", ");
    return change.values.map(([column, after]) => ({
      row: cut(row) ?? "",
      column,
      before: cut(before.get(column)),
      after: cut(after),
    }));
  });
  return { values: all.slice(0, MOST), more: Math.max(0, all.length - MOST) };
}

function cut(value: Shown): Shown {
  return value && value.length > LONGEST ? `${value.slice(0, LONGEST)}…` : value;
}
