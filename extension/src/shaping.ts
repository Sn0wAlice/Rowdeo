// How the tree shows the tables of a connection: in which layout, and through which filter. The
// server is asked for the same lists in all cases. Nothing here needs an editor.

import { shapeKey, type Storage } from "./byTable.ts";

export const LAYOUTS = {
  type: {
    label: "By type",
    detail: "Tables, views and materialized views, each in a group",
  },
  list: {
    label: "One list",
    detail: "Tables and views together, by name",
  },
  prefix: {
    label: "By prefix",
    detail: "Names that start the same way in a group, such as order_items and order_lines",
  },
  all: {
    label: "All tables of the connection",
    detail:
      "One list of schema.table, without databases and schemas to open. Their own menus and routines are not in it",
  },
};
export type Layout = keyof typeof LAYOUTS;

export interface Shape {
  layout: Layout;
  /** As the user wrote it. Empty shows everything. */
  filter: string;
}

/** What the user chose for each connection, on this machine only. */
export class Shapes {
  readonly #storage: Storage;

  constructor(storage: Storage) {
    this.#storage = storage;
  }

  get(connection: string): Shape {
    const { layout, filter } = this.#storage.get<Partial<Shape>>(shapeKey(connection), {});
    // Another version may have kept a layout that this one does not have.
    const known = layout !== undefined && Object.hasOwn(LAYOUTS, layout);
    return { layout: known ? layout : "type", filter: filter ?? "" };
  }

  async set(connection: string, change: Partial<Shape>): Promise<void> {
    const shape = { ...this.get(connection), ...change };
    const plain = shape.layout === "type" && shape.filter === "";
    await this.#storage.update(shapeKey(connection), plain ? undefined : shape);
  }
}

/** One part of a filter, without its `!`. A star stands for anything: then it is the whole name. */
function term(text: string): (path: readonly string[]) => boolean {
  const pieces = text
    .toLowerCase()
    .split("*")
    .map((piece) => piece.replaceAll(/[$()*+.?[\\\]^{|}]/g, "\\$&"));
  const pattern =
    pieces.length > 1 ? new RegExp(`^${pieces.join(".*")}$`, "s") : new RegExp(pieces.join(""));
  return (path) => {
    const name = path.at(-1) ?? "";
    // A table may have a dot in its name too.
    const names = text.includes(".") ? [name, path.slice(-2).join(".")] : [name];
    return names.some((one) => pattern.test(one.toLowerCase()));
  };
}

/** Says which paths `filter` keeps: any of its parts, and none of those that start with `!`. */
export function matcher(filter: string): (path: readonly string[]) => boolean {
  const parts = filter.split(",").map((part) => part.trim());
  const wanted = parts.filter((part) => part !== "" && !part.startsWith("!")).map(term);
  const refused = parts
    .filter((part) => part.startsWith("!"))
    .map((part) => part.slice(1).trim())
    .filter((part) => part !== "")
    .map(term);
  return (path) =>
    (wanted.length === 0 || wanted.some((matches) => matches(path))) &&
    !refused.some((matches) => matches(path));
}

const byName = (a: string, b: string): number => a.localeCompare(b, "en", { numeric: true });

/** The first `depth` words of a name, with what ends them. Undefined when nothing follows. */
const start = (name: string, depth: number): string | undefined =>
  new RegExp(`^(?:[_.\\-\\s]*[^_.\\-\\s]+[_.\\-\\s]+){${String(depth)}}(?=.)`, "s").exec(name)?.[0];

/**
 * Groups of two names or more that start with the same words, then the names left alone. When all of
 * them start with the same word, as in `wp_posts` and `wp_users`, the next one makes the groups.
 */
export function byPrefix<T>(
  items: readonly T[],
  nameOf: (item: T) => string,
): { groups: { label: string; items: T[] }[]; alone: T[] } {
  const sorted = [...items].sort((a, b) => byName(nameOf(a), nameOf(b)));
  const cut = (depth: number): Map<string | undefined, T[]> =>
    Map.groupBy(sorted, (item) => start(nameOf(item), depth)?.toLowerCase());
  let depth = 1;
  let found = cut(depth);
  while (sorted.length > 1 && found.size === 1 && !found.has(undefined)) {
    depth += 1;
    found = cut(depth);
  }
  const groups = [...found]
    .filter(([prefix, items]) => prefix !== undefined && items.length > 1)
    .map(([, items]) => ({ label: start(items.map(nameOf)[0] ?? "", depth) ?? "", items }));
  const grouped = new Set(groups.flatMap(({ items }) => items));
  return { groups, alone: sorted.filter((item) => !grouped.has(item)) };
}

/** Sorted by name, in one list. */
export const inOrder = <T>(items: readonly T[], nameOf: (item: T) => string): T[] =>
  [...items].sort((a, b) => byName(nameOf(a), nameOf(b)));

/** What to write before each name in one list: the only database, if there is one, says nothing. */
export function qualified(paths: readonly (readonly string[])[]): (path: string[]) => string {
  const databases = new Set(paths.map(([database]) => database));
  return (path) => (path.length > 2 && databases.size === 1 ? path.slice(1) : path).join(".");
}

export const hiddenText = (hidden: number, shown: number): string =>
  shown === 0
    ? `The filter hides ${hidden === 1 ? "the only one" : `all ${hidden.toLocaleString("en-US")}`}`
    : `${hidden.toLocaleString("en-US")} more hidden by the filter`;
