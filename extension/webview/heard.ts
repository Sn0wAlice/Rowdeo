// The messages of a live tab, and the names of its channels. No page here: this is tested alone.

import type { Column } from "../src/messages.ts";
import type { Row } from "./rows.ts";

/** Messages kept. The oldest ones go first, and by groups: the grid moves only once for each. */
export const KEPT = 10_000;
const GROUP = 1000;

/**
 * Names between commas. Quotes keep a comma or a space at an edge, as in SQL. The case is kept as
 * it is written: nothing here reads a name as a database would.
 */
export function channelsIn(text: string): string[] {
  const names = [...text.matchAll(/\s*("(?:[^"]|"")*"|[^,]+)/g)].map(([, part = ""]) => {
    const name = part.trim();
    return /^".*"$/s.test(name) ? name.slice(1, -1).replaceAll('""', '"') : name;
  });
  return [...new Set(names)].filter((name) => name !== "");
}

/** Of this machine, in an order that sorts well. */
export function timeOf(date: Date): string {
  const two = (value: number, digits = 2): string => String(value).padStart(digits, "0");
  const day = [date.getFullYear(), two(date.getMonth() + 1), two(date.getDate())].join("-");
  const time = [date.getHours(), date.getMinutes(), date.getSeconds()].map((n) => two(n)).join(":");
  return `${day} ${time}.${two(date.getMilliseconds(), 3)}`;
}

/** Every message that is still there, as the rows of a grid. */
export class Heard {
  columns: Column[] = [];
  #rows: { number: number; row: Row }[] = [];
  /** Of the last message, counted from the opening of the tab. */
  #last = 0;
  /** What the numbers of this listening start from. */
  #start = 0;
  /** Those that the driver had to leave out. */
  missed = 0;
  /** Those that made room for others. */
  dropped = 0;

  get count(): number {
    return this.#rows.length;
  }

  get(index: number): Row {
    return this.#rows[index]?.row ?? [];
  }

  label(index: number): string {
    return (this.#rows[index]?.number ?? 0).toLocaleString("en-US");
  }

  /** The driver counts from 1 again. The first of its columns is this number. */
  begin(columns: Column[]): void {
    this.columns = [{ name: "received", typeName: "local time" }, ...columns.slice(1)];
    this.#start = this.#last;
  }

  /** Says how many of the first rows are gone. */
  add(rows: Row[], received: string): number {
    for (const [count, ...cells] of rows) {
      const number = this.#start + Number(count);
      this.missed += number - this.#last - 1;
      this.#last = number;
      this.#rows.push({ number, row: [received, ...cells] });
    }
    const extra = this.count - KEPT;
    if (extra < GROUP) {
      return 0;
    }
    this.#rows.splice(0, extra);
    this.dropped += extra;
    return extra;
  }

  clear(): void {
    this.#rows = [];
    this.missed = this.dropped = 0;
  }
}
