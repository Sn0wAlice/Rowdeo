// What the page that joins and stacks works out by itself.

import type { Combination, CombinedSource } from "../src/messages.ts";
import { distinctNames } from "../src/names.ts";
import { matchColumns } from "./mapping.ts";

type Join = Extract<Combination, { type: "join" }>;
type Stack = Extract<Combination, { type: "stack" }>;

const simple = (name: string): string => name.toLowerCase().replaceAll(/[^\p{L}\p{N}]/gu, "");

/** `public.customers` and `Customers.csv` make `customers` and `customer`. */
function words(name: string): string[] {
  const last = simple(
    name
      .replace(/ \(\d+\)$/, "")
      .replace(/\.(csv|tsv|txt|gz|xls\w|ods|parquet|avro|arrow)$/i, "")
      .split(/[.›]/)
      .at(-1) ?? "",
  );
  return [last, last.replace(/s$/, ""), last.replace(/ies$/, "y")];
}

/** The columns that most likely tell which rows go together. Empty when nothing says so. */
export function guessPairs(left: CombinedSource, right: CombinedSource): Join["on"] {
  const names = ({ columns }: CombinedSource): string[] => columns.map(({ name }) => name);
  const [ours, theirs] = [names(left), names(right)];
  // `customer_id` here, and `id` in `customers`.
  const link = (from: string[], to: CombinedSource): [number, number] | undefined => {
    const key = to.key.length === 1 ? (to.key[0] ?? "") : "id";
    const at = names(to).findIndex((name) => simple(name) === simple(key));
    const wanted = words(to.name).map((word) => word + simple(key));
    const own = from.findIndex((name) => wanted.includes(simple(name)));
    return at < 0 || own < 0 ? undefined : [own, at];
  };
  const forward = link(ours, right);
  if (forward) {
    return [{ left: forward[0], right: forward[1] }];
  }
  const back = link(theirs, left);
  if (back) {
    return [{ left: back[1], right: back[0] }];
  }
  const same = matchColumns(ours, theirs).flatMap((right, left) =>
    right < 0 ? [] : [{ left, right }],
  );
  for (const [side, { key, columns }] of [["left", left] as const, ["right", right] as const]) {
    const own = same.filter((pair) => key.includes(columns[pair[side]]?.name ?? ""));
    if (key.length > 0 && own.length === key.length) {
      return own;
    }
  }
  return same.slice(0, 1);
}

/** All the columns of both sources, each with a name of its own. */
export function joinColumns(sources: CombinedSource[]): Join["columns"] {
  const all = sources.flatMap(({ columns }, source) =>
    columns.map(({ name }, column) => ({ name, source, column })),
  );
  const count = new Map<string, number>();
  for (const { name } of all) {
    count.set(name, (count.get(name) ?? 0) + 1);
  }
  const from = distinctNames(sources.map(({ name }) => name));
  const names = distinctNames(
    all.map(({ name, source }) =>
      count.get(name) === 1 ? name : `${name} (${from[source] ?? ""})`,
    ),
  );
  return all.map((column, at) => ({ ...column, name: names[at] ?? column.name }));
}

/** Columns with the same name go together. Those that a source does not have come last. */
export function stackColumns(sources: CombinedSource[]): Stack["columns"] {
  const stacked: Stack["columns"] = [];
  sources.forEach(({ columns }, source) => {
    const names = columns.map(({ name }) => name);
    const known = stacked.map(({ name }) => name);
    const matches = matchColumns(known, names);
    stacked.forEach(({ from }, at) => {
      const match = matches[at] ?? -1;
      from.push(match < 0 ? null : match);
    });
    names.forEach((name, column) => {
      if (!matches.includes(column)) {
        stacked.push({
          name,
          from: sources.map((_, at) => (at === source ? column : null)).slice(0, source + 1),
        });
      }
    });
  });
  return stacked;
}

/** A name that no column has yet. */
export const originName = (names: string[]): string =>
  distinctNames([...names, "source"]).at(-1) ?? "source";
