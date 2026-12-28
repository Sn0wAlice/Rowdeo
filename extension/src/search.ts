// Looks for a text in every table below a node: which tables to read, for how long, and what was
// found. The driver writes the filter of each table; nothing here knows any SQL.

import { randomUUID } from "node:crypto";
import type { Batch, Column, Node } from "./messages.ts";
import { SidecarError } from "./sidecar.ts";

/** Each table is a query on a connection of its own. */
const AT_ONCE = 3;
export const SECONDS = 10;
/** Rows read in each table. */
export const ROWS = 20;
/** Characters of a value, and how many of them come before what was found. */
const LONGEST = 120;
const BEFORE = 10;

export interface Wanted {
  text: string;
  /** The node to look below. */
  path: string[];
  /** Otherwise only the names of tables and columns. */
  values: boolean;
}

export interface Table {
  path: string[];
  kind: Node["kind"];
}

/** A value, cut around what was found. `match`: where that starts and ends. */
export interface Cell {
  column: string;
  text: string;
  match: [number, number];
}

export interface Found extends Table {
  /** The text is in the name of the table. */
  named: boolean;
  /** The columns with the text in their name. */
  columns: string[];
  /** Finds the rows again. Null when there are none. */
  filter: string | null;
  rows: number;
  /** There are more rows than `ROWS`. */
  more: boolean;
  cells: Cell[];
}

/** A table that was not read in full, or a node whose tables are not known. */
export interface Left extends Table {
  reason: string;
  filter: string | null;
}

export interface Progress {
  /** Still looking for the tables. */
  listing: boolean;
  tables: number;
  done: number;
  /** Columns that the search never reads. */
  unread: number;
}

/** `found` and `left` are called as soon as there is something to say. */
export interface Report {
  progress: (progress: Progress) => void;
  found: (found: Found) => void;
  left: (left: Left) => void;
}

/** Asks the sidecar, for one session. */
export type Ask = <T>(method: string, params: object) => Promise<T>;

/** Where `text` is in `value`, in any case. */
export function find(value: string, text: string): [number, number] | undefined {
  const lower = value.toLowerCase();
  const at = lower.indexOf(text.toLowerCase());
  // A few letters change length with their case: the place would be wrong.
  return at < 0 || lower.length !== value.length ? undefined : [at, at + text.length];
}

const oneLine = (text: string): string => text.replaceAll(/\s+/g, " ").toWellFormed();

/** The cells of a row that hold `text`. */
export function cellsWith(
  columns: readonly Column[],
  row: readonly (string | null)[],
  text: string,
): Cell[] {
  return columns.flatMap(({ name }, i) => {
    const value = row[i] ?? "";
    const place = find(value, text);
    if (!place) {
      return [];
    }
    const from = Math.max(0, place[0] - BEFORE);
    const before = (from > 0 ? "…" : "") + oneLine(value.slice(from, place[0]));
    const match = oneLine(value.slice(...place)).slice(0, LONGEST);
    const to = Math.max(place[1], from + LONGEST);
    const after = oneLine(value.slice(place[1], to)) + (to < value.length ? "…" : "");
    const cell: Cell = {
      column: name,
      text: before + match + after,
      match: [before.length, before.length + match.length],
    };
    return [cell];
  });
}

/** The connection is gone: the other tables would only say it again. */
const isFatal = (error: unknown): boolean =>
  error instanceof SidecarError && ["connection", "unknownSession"].includes(error.kind);

const messageOf = (error: unknown): string =>
  error instanceof Error ? error.message : String(error);

/**
 * Lists the tables and views below `path`, one node at a time. `left` is told of a node that the
 * server does not let read, and `listed` of the end of each one. Rejects when `path` cannot be read,
 * or when the connection is lost.
 */
export async function tablesBelow(
  ask: Ask,
  path: string[],
  signal: AbortSignal,
  report: {
    table: (table: Table & { node: Node }) => void;
    left: (place: Table, reason: string) => void;
    listed: (place: Table) => void | Promise<void>;
  },
): Promise<void> {
  const { nodes } = await ask<{ nodes: Node[] }>("introspect", { path });
  for (const node of nodes) {
    if (signal.aborted) {
      return;
    }
    const { kind, name } = node;
    const place = { path: [...path, name], kind };
    if (kind !== "database" && kind !== "schema") {
      report.table({ ...place, node });
      continue;
    }
    try {
      await tablesBelow(ask, place.path, signal, report);
    } catch (error) {
      if (isFatal(error)) {
        throw error;
      }
      report.left(place, messageOf(error));
    }
    await report.listed(place);
  }
}

/**
 * Resolves at the end, or once `signal` has stopped what runs on the server. Rejects when the
 * connection is lost.
 */
export async function search(
  ask: Ask,
  { text, path, values }: Wanted,
  signal: AbortSignal,
  report: Report,
): Promise<void> {
  const progress: Progress = { listing: true, tables: 0, done: 0, unread: 0 };
  const tell = (): void => {
    report.progress({ ...progress });
  };

  const tables: Table[] = [];
  tell();
  await tablesBelow(ask, path, signal, {
    table: ({ path, kind }) => {
      progress.tables = tables.push({ path, kind });
    },
    left: (place, reason) => {
      report.left({ ...place, reason, filter: null });
    },
    listed: tell,
  });
  progress.listing = false;
  // The rows of a view are often those of a table, and take longer to read.
  tables.sort((a, b) => Number(a.kind === "view") - Number(b.kind === "view"));
  tell();

  /** Throws when the rows could not all be read. */
  const read = async (table: Table, filter: string): Promise<Partial<Found>> => {
    const queryId = randomUUID();
    const late = AbortSignal.timeout(SECONDS * 1000);
    let ended = false;
    const stop = (): void => {
      if (!ended) {
        // The answer to `fetch` tells what happened.
        ask("cancel", { queryId }).catch(() => undefined);
      }
    };
    AbortSignal.any([signal, late]).addEventListener("abort", stop);
    try {
      const page = { path: table.path, filter, sort: null, limit: ROWS + 1, offset: 0 };
      await ask("table", { queryId, table: page });
      let columns: Column[] = [];
      const rows: (string | null)[][] = [];
      for (let done = false; !done;) {
        const batch = await ask<Batch>("fetch", { queryId, maxRows: ROWS + 1 });
        columns = batch.columns ?? columns;
        rows.push(...batch.rows);
        done = batch.done;
      }
      const shown = rows.slice(0, ROWS);
      return {
        rows: shown.length,
        more: rows.length > ROWS,
        cells: shown.flatMap((row) => cellsWith(columns, row, text)),
      };
    } catch (error) {
      throw late.aborted ? new Error(`not finished after ${String(SECONDS)} seconds`) : error;
    } finally {
      ended = true;
    }
  };

  const look = async (table: Table): Promise<void> => {
    let filter: string | null = null;
    const found: Found = {
      ...table,
      named: find(table.path.at(-1) ?? "", text) !== undefined,
      columns: [],
      filter: null,
      rows: 0,
      more: false,
      cells: [],
    };
    try {
      const plan = await ask<{ columns: string[]; filter: string | null; unread: string[] }>(
        "search",
        { path: table.path, text },
      );
      found.columns = plan.columns.filter((name) => find(name, text));
      if (values && !signal.aborted) {
        progress.unread += plan.unread.length;
        filter = plan.filter;
        if (filter !== null) {
          Object.assign(found, await read(table, filter));
          found.filter = found.rows > 0 ? filter : null;
        }
      }
    } catch (error) {
      if (signal.aborted) {
        return;
      }
      if (isFatal(error)) {
        throw error;
      }
      report.left({ ...table, reason: messageOf(error), filter });
    }
    if (found.named || found.columns.length > 0 || found.rows > 0) {
      report.found(found);
    }
    progress.done += 1;
    tell();
  };

  let next = 0;
  let failed = false;
  const work = async (): Promise<void> => {
    for (let table = tables[next++]; table && !signal.aborted && !failed; table = tables[next++]) {
      try {
        await look(table);
      } catch (error) {
        failed = true;
        throw error;
      }
    }
  };
  await Promise.all(Array.from({ length: AT_ONCE }, work));
}

const count = (n: number, one: string, many = `${one}s`): string =>
  `${n.toLocaleString("en-US")} ${n === 1 ? one : many}`;

/** What was read, and what was not. `state` is an error when one ended the search. */
export function summary(
  { listing, tables, done, unread }: Progress,
  state: "running" | "stopped" | "done" | Error,
  { found, left, values }: { found: number; left: number; values: boolean },
): string {
  const matches = found === 0 ? "nothing found" : `found in ${count(found, "table")}`;
  if (state === "running") {
    const step = listing
      ? `Listing the tables: ${count(tables, "table")}`
      : `Searching: ${done.toLocaleString("en-US")} of ${count(tables, "table")}`;
    return `${step}, ${matches}${found === 0 ? " yet" : ""}…`;
  }
  const facts: string[] = [];
  if (state instanceof Error && tables === 0) {
    return `The search could not start: ${state.message}`;
  }
  if (state instanceof Error) {
    facts.push(`The search ended before its time: ${state.message}`);
  }
  const all = state === "done";
  const searched = all
    ? count(tables, "table")
    : `${done.toLocaleString("en-US")} of ${count(tables, "table")}`;
  const verb = values ? "searched" : "searched by name";
  facts.push(
    `${state === "stopped" ? "Stopped. " : ""}${searched} ${verb}, ${matches}${listing ? ", some may not be listed" : ""}`,
  );
  if (left > 0) {
    facts.push(`${left.toLocaleString("en-US")} not read in full: see the end of the list`);
  }
  if (unread > 0) {
    facts.push(
      `${count(unread, "column")} left out: binary, nested, true or false, or of the server itself`,
    );
  }
  return `${facts.join(". ")}.`;
}
