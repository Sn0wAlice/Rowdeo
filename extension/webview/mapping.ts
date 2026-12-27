// Which column of the source goes where.

import type { Column } from "../src/messages.ts";

const simple = (name: string): string => name.toLowerCase().replaceAll(/[\s_-]/g, "");

/** For each column of the table, the index of the source column with its name, or -1. */
export function matchColumns(table: string[], source: string[]): number[] {
  const free = new Set(source.keys());
  const found = table.map(() => -1);
  // The same name first: `ID` and `id` may both be there.
  for (const same of [
    (a: string, b: string) => a === b,
    (a: string, b: string) => simple(a) === simple(b),
  ]) {
    table.forEach((name, index) => {
      const at = [...free].find((at) => same(name, source[at] ?? ""));
      if (found[index] === -1 && at !== undefined) {
        found[index] = at;
        free.delete(at);
      }
    });
  }
  return found;
}

/** The type of a field of a collection: the one that its documents have, if they agree. */
export function fieldType(name: string, proposed: string, known: Column[]): string {
  const type = known.find((column) => column.name === name)?.typeName;
  return type === undefined || ["number", "mixed", "null"].includes(type) ? proposed : type;
}

/** `Sales 2024.csv.gz` makes `Sales 2024`. */
export const tableName = (file: string): string =>
  file.replace(/\.gz$/i, "").replace(/(?<=.)\.[^.]+$/, "");
