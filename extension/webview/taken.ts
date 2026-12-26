import { covers, describe, type Column } from "./chart.ts";
import type { Value } from "./edits.ts";
import type { Source, Viewer } from "./viewer.ts";

const MAX_ROWS = 100_000;

/** Where charts and pivot tables take their rows. */
export interface Grid {
  source: () => Source | undefined;
  viewer: Viewer;
  /** `which`: what the loaded rows have in common. */
  scope: () => { complete: boolean; which: string };
}

export interface Taken {
  columns: Column[];
  rows: (readonly Value[])[];
  /** Which rows these are, in words. */
  covered: string;
  /** Already counted: how many rows there are would say nothing. */
  grouped?: boolean;
}

/** The selected cells, or every loaded row, as they are now: they do not move while more load. */
export function take({ source, viewer, scope }: Grid): Taken | undefined {
  const from = source();
  if (!from?.count) {
    return undefined;
  }
  const area = viewer.area();
  const selected = area !== undefined && area.bottom > area.top;
  const { top, bottom, left, right } = selected
    ? area
    : { top: 0, bottom: from.count - 1, left: 0, right: from.columns.length - 1 };
  const rows: (readonly Value[])[] = [];
  let gone = 0;
  let index = top;
  for (; index <= bottom && rows.length < MAX_ROWS; index++) {
    // They are about to leave the table.
    if (from.rowMark?.(index) === "deleted") {
      gone++;
    } else {
      rows.push(from.get(index).slice(left, right + 1));
    }
  }
  const names = from.columns.slice(left, right + 1).map(({ name }) => name);
  const of = bottom - top + 1 - gone;
  return {
    columns: describe(names, rows),
    rows,
    covered: covers({ read: rows.length, of, selected, ...scope() }),
  };
}
