// What was run, on this machine only. The sidecar said before what of the SQL may be written
// (`keep.rs`). Nothing here needs an editor.

import { randomUUID } from "node:crypto";
import { isPartOf } from "./account.ts";
import { Shelf, type Kept } from "./shelf.ts";

/** What the sidecar lets the history keep of a script. */
export interface Remembered {
  text: string;
  /** Nothing was left out: it can run again. */
  whole: boolean;
}

export interface Ran extends Remembered {
  /** Id of the connection. */
  connection: string;
  /** When it started, in milliseconds. */
  at: number;
  /** Spent by the server and on the way, not by the user looking at the rows. */
  ms: number;
  end: "done" | "failed" | "cancelled";
  /** Null when no statement returns any. */
  rows: number | null;
  /** Null when no statement says so. */
  affected: number | null;
}

export class History {
  readonly #shelf: Shelf<Ran>;
  readonly #most: number;
  readonly #bytes: number;

  constructor(folder: string, most = 500, bytes = 5_000_000) {
    this.#shelf = new Shelf(folder);
    this.#most = most;
    this.#bytes = bytes;
  }

  get folder(): string {
    return this.#shelf.folder;
  }

  /** The last ones first. */
  async list(): Promise<Kept<Ran>[]> {
    return (await this.#shelf.list()).reverse();
  }

  async isEmpty(): Promise<boolean> {
    return (await this.#shelf.ids()).length === 0;
  }

  /** The oldest ones make room. */
  async add(ran: Ran): Promise<void> {
    // The names of the files are in the order of time.
    await this.#shelf.save(ran, `${String(ran.at).padStart(15, "0")}-${randomUUID()}`);
    let bytes = 0;
    for (const [index, id] of (await this.#shelf.ids()).reverse().entries()) {
      bytes += await this.#shelf.size(id);
      if (index > 0 && (index >= this.#most || bytes > this.#bytes)) {
        await this.#shelf.remove(id);
      }
    }
  }

  async remove(id: string): Promise<void> {
    await this.#shelf.remove(id);
  }

  async clear(): Promise<void> {
    await this.#shelf.clear();
  }

  /**
   * A connection is being deleted. Never the runs of those that this window does not know: the
   * profiles of VS Code share this folder, and each has its own connections.
   */
  async forget(connection: string): Promise<void> {
    for (const run of await this.#shelf.list()) {
      if (isPartOf(run.connection, connection)) {
        await this.#shelf.remove(run.id);
      }
    }
  }
}

const count = (value: number, one: string): string =>
  `${value.toLocaleString("en-US")} ${one}${value === 1 ? "" : "s"}`;

export function duration(ms: number): string {
  if (ms < 1000) {
    return `${String(Math.round(ms))} ms`;
  }
  const seconds = ms / 1000;
  return seconds < 60
    ? `${seconds.toFixed(1)} s`
    : `${String(Math.floor(seconds / 60))} min ${String(Math.floor(seconds % 60))} s`;
}

/** How it ended, in a few words. */
export function outcome({ end, rows, affected, ms }: Ran): string {
  if (end !== "done") {
    return end === "failed" ? "Failed" : "Cancelled";
  }
  const parts = [
    ...(rows === null ? [] : [count(rows, "row")]),
    ...(affected === null ? [] : [`${affected.toLocaleString("en-US")} affected`]),
  ];
  return [parts.join(", ") || "Done", duration(ms)].join(", ");
}

/** The start of a query, on one line, without the comments above it. */
export function firstLine(text: string): string {
  const code = text.replace(/^(\s+|(--|\/\/)[^\n]*(\n|$)|\/\*[\s\S]*?\*\/)+/, "");
  const line = (code || text).replaceAll(/\s+/g, " ").trim();
  return line.length > 80 ? `${line.slice(0, 79)}…` : line;
}

export interface Day<T> {
  /** Midnight, here. */
  at: number;
  label: string;
  runs: T[];
}

/** By day of this machine, in the order they come. */
export function byDay<T extends { at: number }>(runs: readonly T[], now: number): Day<T>[] {
  const midnight = (at: number, days = 0): number => {
    const date = new Date(at);
    return new Date(date.getFullYear(), date.getMonth(), date.getDate() + days).getTime();
  };
  const names = new Map([
    [midnight(now), "Today"],
    [midnight(now, -1), "Yesterday"],
  ]);
  const days = new Map<number, T[]>();
  for (const run of runs) {
    const day = midnight(run.at);
    days.set(day, [...(days.get(day) ?? []), run]);
  }
  return [...days].map(([at, those]) => {
    const written = new Date(at).toLocaleDateString("en-US", { dateStyle: "medium" });
    return { at, label: names.get(at) ?? written, runs: those };
  });
}
