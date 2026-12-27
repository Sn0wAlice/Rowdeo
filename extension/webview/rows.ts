import type { Batch, Column } from "../src/messages.ts";

/** `undefined`: the document does not have this field. */
export type Row = (string | null | undefined)[];

const PARSED_BATCHES = 4;

/** Rows of one statement. Batches stay in JSON; only those on screen are parsed. */
export class Rows {
  readonly columns: Column[];
  readonly #batches: { start: number; json: string; missing: Batch["missing"] }[] = [];
  readonly #parsed = new Map<number, Row[]>();
  count = 0;
  /** What `undefined` stands for here. */
  readonly absent = "missing";
  affected: number | null = null;

  constructor(columns: Column[]) {
    this.columns = columns;
  }

  add(json: string, count: number, missing: Batch["missing"] = []): void {
    if (count > 0) {
      this.#batches.push({ start: this.count, json, missing });
      this.count += count;
    }
  }

  /** All the rows so far, as they came. */
  json(): string[] {
    return this.#batches.map(({ json }) => json);
  }

  get(index: number): Row {
    let [low, high] = [0, this.#batches.length - 1];
    while (low < high) {
      const middle = Math.ceil((low + high) / 2);
      if ((this.#batches[middle]?.start ?? 0) <= index) {
        low = middle;
      } else {
        high = middle - 1;
      }
    }
    const batch = this.#batches[low];
    if (!batch) {
      return [];
    }
    let rows = this.#parsed.get(low);
    if (!rows) {
      rows = JSON.parse(batch.json) as Row[];
      for (const [row, column] of batch.missing) {
        rows[row]?.splice(column, 1, undefined);
      }
    }
    // Last in, last out.
    this.#parsed.delete(low);
    this.#parsed.set(low, rows);
    for (const oldest of this.#parsed.keys()) {
      if (this.#parsed.size <= PARSED_BATCHES) {
        break;
      }
      this.#parsed.delete(oldest);
    }
    return rows[index - batch.start] ?? [];
  }
}

export interface Window {
  /** Of the scrolled content. */
  height: number;
  first: number;
  last: number;
  /** Where to draw the first row. */
  top: number;
}

/** Browsers clamp elements at about 33 million pixels. */
const MAX_HEIGHT = 30_000_000;

/** Where to scroll to, so that a row is on screen: nowhere else when it already is. */
export function scrollFor(
  index: number,
  count: number,
  rowHeight: number,
  scrollTop: number,
  viewHeight: number,
): number {
  const view = visibleRows(count, rowHeight, scrollTop, viewHeight);
  const fitting = Math.max(1, Math.floor(viewHeight / rowHeight));
  if (index >= view.first && index < view.first + fitting) {
    return scrollTop;
  }
  const first = index < view.first ? index : index - fitting + 1;
  return view.height < count * rowHeight
    ? (first / (count - fitting)) * (view.height - viewHeight)
    : first * rowHeight;
}

/** Rows to draw for a scroll position. */
export function visibleRows(
  count: number,
  rowHeight: number,
  scrollTop: number,
  viewHeight: number,
): Window {
  const fitting = Math.ceil(viewHeight / rowHeight) + 1;
  const full = count * rowHeight;
  const height = Math.min(full, MAX_HEIGHT);
  let first = Math.floor(scrollTop / rowHeight);
  let top = first * rowHeight;
  if (full > MAX_HEIGHT) {
    // The scrollbar then stands for a position in the rows, no longer for pixels.
    const ratio = Math.min(1, scrollTop / (height - viewHeight));
    const lastFirst = count - Math.floor(viewHeight / rowHeight);
    first = Math.round(ratio * lastFirst);
    top = scrollTop;
  }
  first = Math.max(0, Math.min(first, count - 1));
  return { height, first, last: Math.min(count, first + fitting), top };
}
