// What the links between tables lead to, and how they are said.

import type { Column, Relation } from "./messages.ts";

type Row = readonly (string | null)[];

/** `customers`, or `shop.customers` when it is not next to the table at `path`. */
export function nameOf(relation: Relation, path: readonly string[]): string {
  const other = relation.path;
  const beside = path.slice(0, -1).every((name, i) => name === other[i]);
  return other.slice(beside ? -1 : -2).join(".");
}

/** Those that lead somewhere from `row`: NULL refers to nothing. Of one column, or of them all. */
export function leading(
  relations: readonly Relation[],
  columns: readonly Column[],
  row: Row,
  column: string | null,
): Relation[] {
  const filled = new Set(columns.flatMap(({ name }, i) => (row[i] == null ? [] : [name])));
  return relations.filter(
    (relation) =>
      relation.columns.every((name) => filled.has(name)) &&
      (column === null || relation.columns.includes(column)),
  );
}

/** What the other table must have: its columns, with the types and the values of the row. */
export function wantedBy(
  relation: Relation,
  columns: readonly Column[],
  row: Row,
): { columns: Column[]; row: (string | null)[] } {
  const at = relation.columns.map((name) => columns.findIndex((column) => column.name === name));
  return {
    columns: relation.others.map((name, i) => ({
      name,
      typeName: columns[at[i] ?? -1]?.typeName ?? "",
    })),
    row: at.map((index) => row[index] ?? null),
  };
}

const MOST = 5;

/** The links of a column, for its header. */
export function hint(links: readonly Relation[], path: readonly string[]): string {
  const lines = links.map((relation) => {
    const { others, incoming, guessed } = relation;
    const name = nameOf(relation, path);
    const there =
      others.length === 1 ? `${name}.${others.join()}` : `${name} (${others.join(", ")})`;
    const link = incoming ? `Referred to by ${there}` : `Refers to ${there}`;
    return guessed ? `Not declared, guessed from the names: r${link.slice(1)}` : link;
  });
  const others = lines.length - MOST;
  return [...lines.slice(0, MOST), ...(others > 0 ? [`and ${String(others)} more`] : [])].join(
    "\n",
  );
}

/** Name of the button that follows these links. */
export function invitation(links: readonly Relation[], path: readonly string[]): string {
  const [only, ...others] = links;
  if (!only || others.length > 0) {
    return `Choose among ${String(links.length)} related tables`;
  }
  const name = nameOf(only, path);
  return only.guessed ? `Perhaps related: ${name} (guessed)` : `Go to the related rows of ${name}`;
}
