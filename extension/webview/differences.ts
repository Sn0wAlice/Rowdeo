// What the comparison page works out by itself.

import type {
  ColumnPair,
  ComparedSide,
  DifferenceCounts,
  DifferenceKind,
  SideName,
} from "../src/messages.ts";
import { matchColumns } from "./mapping.ts";

/** Columns with the same name go together. The key is the one of either side, if both have it. */
export function pairColumns(left: ComparedSide, right: ComparedSide): ColumnPair[] {
  const names = ({ columns }: ComparedSide): string[] => columns.map(({ name }) => name);
  const pairs = matchColumns(names(left), names(right)).flatMap((right, left) =>
    right < 0 ? [] : [{ left, right, key: false }],
  );
  for (const side of ["left", "right"] as const) {
    const { key, columns } = side === "left" ? left : right;
    const isKey = (pair: ColumnPair): boolean => key.includes(columns[pair[side]]?.name ?? "");
    if (key.length > 0 && pairs.filter(isKey).length === key.length) {
      return pairs.map((pair) => ({ ...pair, key: isKey(pair) }));
    }
  }
  return pairs;
}

/** The changes that make each side like the other, and how many rows they touch. */
export function changesTo(
  to: SideName,
  { onlyLeft, onlyRight, changed }: DifferenceCounts,
): { insert: number; update: number; delete: number } {
  return to === "right"
    ? { insert: onlyLeft, update: changed, delete: onlyRight }
    : { insert: onlyRight, update: changed, delete: onlyLeft };
}

/** The first kind that has something to show. */
export const firstKind = (counts: DifferenceCounts): DifferenceKind | undefined =>
  (["changed", "onlyLeft", "onlyRight"] as const).find((kind) => counts[kind] > 0);

const some = (count: number, one: string): string =>
  `${count.toLocaleString("en-US")} ${one}${count === 1 ? "" : "s"}`;

/** In the status line: what matters first. */
export function summary(counts: DifferenceCounts): string[] {
  const differences = counts.changed + counts.onlyLeft + counts.onlyRight;
  if (differences === 0) {
    return ["No differences", `${some(counts.same, "row")} the same on both sides`];
  }
  return [some(differences, "difference"), `${some(counts.same, "row")} the same on both sides`];
}
