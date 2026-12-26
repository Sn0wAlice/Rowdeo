// Which cells of the grid are selected.

export interface Cell {
  row: number;
  column: number;
}

// ponytail: one rectangle; add a list of them if picking scattered rows is asked for.
export interface Selection {
  /** The cell the keyboard moves. */
  focus: Cell;
  /** The opposite corner. */
  anchor: Cell;
  /** Goes over the edges of the rectangle, and over the rows still to load. */
  whole?: "rows" | "columns" | "all";
}

/** All sides are included. */
export interface Area {
  top: number;
  bottom: number;
  left: number;
  right: number;
}

/** Undefined when nothing is left of it. */
export function areaOf(
  selection: Selection | undefined,
  rows: number,
  columns: number,
): Area | undefined {
  if (!selection || rows === 0 || columns === 0) {
    return undefined;
  }
  const { focus, anchor, whole } = selection;
  const allRows = whole === "columns" || whole === "all";
  const allColumns = whole === "rows" || whole === "all";
  const area = {
    top: allRows ? 0 : Math.min(focus.row, anchor.row),
    bottom: allRows ? rows - 1 : Math.min(Math.max(focus.row, anchor.row), rows - 1),
    left: allColumns ? 0 : Math.min(focus.column, anchor.column),
    right: allColumns ? columns - 1 : Math.min(Math.max(focus.column, anchor.column), columns - 1),
  };
  return area.top > area.bottom || area.left > area.right ? undefined : area;
}

export const isIn = (area: Area | undefined, row: number, column: number): boolean =>
  area !== undefined &&
  row >= area.top &&
  row <= area.bottom &&
  column >= area.left &&
  column <= area.right;

export const isOneCell = (area: Area): boolean =>
  area.top === area.bottom && area.left === area.right;
