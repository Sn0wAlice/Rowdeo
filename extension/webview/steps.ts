// What became of each statement of a script.

import type { Statement } from "../src/messages.ts";

export type RunState = "idle" | "running" | "paused" | "done" | "failed" | "cancelled";

/** What a statement gave so far. */
export interface Given {
  readonly columns: readonly unknown[];
  readonly count: number;
  readonly affected: number | null;
}

export interface Step {
  icon: "ok" | "busy" | "error" | "none";
  text: string;
}

const number = new Intl.NumberFormat("en-US");
const rows = (count: number): string => `${number.format(count)} row${count === 1 ? "" : "s"}`;

/** Said once a statement is over. Empty when it has rows to show, even none. */
export function effect(statement: Statement | undefined, given: Given): string {
  if (given.columns.length > 0) {
    return "";
  }
  // PostgreSQL also counts 0 rows for a SET or a CREATE.
  return given.affected || (given.affected === 0 && statement?.counts)
    ? `${rows(given.affected)} affected`
    : "Done";
}

/** `ended`: how many statements are over. They run in order, until the first error. */
export function stepOf(
  index: number,
  ended: number,
  state: RunState,
  statement: Statement | undefined,
  given: Given | undefined,
): Step {
  if (index < ended) {
    return { icon: "ok", text: given ? effect(statement, given) || rows(given.count) : "Done" };
  }
  if (index > ended) {
    const waits = state === "running" || state === "paused";
    return { icon: "none", text: waits ? "" : "Not run" };
  }
  const soFar = given?.count ? `${rows(given.count)} so far` : "";
  switch (state) {
    case "running":
      return { icon: "busy", text: soFar || "Running…" };
    case "failed":
      return { icon: "error", text: "Failed" };
    case "cancelled":
      return { icon: "none", text: "Cancelled" };
    default:
      return { icon: "none", text: soFar };
  }
}

/** The facts of a whole script, the most useful first. */
export function progress(
  statements: readonly Statement[],
  given: readonly (Given | undefined)[],
  ended: number,
  state: RunState,
): string[] {
  const total = statements.length;
  const at = `${number.format(Math.min(ended + 1, total))} of ${number.format(total)}`;
  const now = {
    idle: "",
    running: `Running ${at}`,
    paused: `Paused at ${at}: there may be more rows`,
    done: `${number.format(total)} statements done`,
    failed: `Failed at ${at}`,
    cancelled: `Cancelled at ${at}`,
  }[state];
  const affected = given.reduce((sum, one) => sum + (one?.affected ?? 0), 0);
  return affected > 0 ? [now, `${rows(affected)} affected`] : [now];
}
