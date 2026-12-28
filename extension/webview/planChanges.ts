// What changed between two plans, in words. It describes, and never advises: no index can be the
// best way. A step that has no clear twin on the other side is said to be on one side only.

import type { Plan, PlanReads, PlanPair, PlanStep } from "../src/messages.ts";
import { linesOf, rowsText, shareText, timeText, title, type Line } from "./planning.ts";

export type Side = "left" | "right";

export interface Change {
  /** Where the step is in each tree, or null when it is not there. */
  left: string | null;
  right: string | null;
  title: string;
  says: string[];
}

/** From how many times more or fewer rows, or time, a change is told. */
const FAR = 2;
/** Of the shares. */
const POINTS = 0.1;
/** Shorter times change from one run to the next. */
const SHORT = 1;

/** What is left out above, for the user. */
export const LEFT_OUT =
  "Small changes are left out: rows and times under 2 times, times under 1 ms, shares under 10 points.";

const isFar = (left: number, right: number): boolean => {
  // Servers never guess less than a row, even where they expect none.
  const [low, high] = [Math.max(Math.min(left, right), 1), Math.max(left, right)];
  return high / low >= FAR;
};

/** `[now, before]`, to say one instead of the other. */
function way({ how, index }: PlanReads): [string, string] {
  switch (how.type) {
    case "table":
      return ["Reads the table without an index", "reading the table without an index"];
    case "wholeIndex":
      return [`Goes through the index ${index ?? ""}`, `going through the index ${index ?? ""}`];
    case "index": {
      const name = index === null ? "an index" : `the index ${index}`;
      return [`Uses ${name}`, `using ${name}`];
    }
    case "part":
      return [`Reads ${how.of}`, how.of];
  }
}

function differences(left: PlanStep, right: PlanStep, plans: Record<Side, Plan>): string[] {
  const says: string[] = [];
  if (left.reads && right.reads) {
    const [now, before] = [way(right.reads)[0], way(left.reads)[1]];
    if (way(left.reads)[0] !== now) {
      says.push(`${now} instead of ${before}`);
    }
  }
  const measured = plans.left.measured && plans.right.measured;
  const never = (step: PlanStep): boolean => step.loops === 0;
  if (measured && never(left) !== never(right)) {
    says.push(never(right) ? "Never ran, but did on the left" : "Ran, but never did on the left");
    return says;
  }
  if (left.estimated !== null && right.estimated !== null) {
    if (isFar(left.estimated, right.estimated)) {
      const [now, before] = [rowsText(right.estimated), rowsText(left.estimated)];
      says.push(`Estimated at ${now} rows instead of ${before}`);
    }
  }
  if (measured && left.rows !== null && right.rows !== null && isFar(left.rows, right.rows)) {
    says.push(`Gave ${rowsText(right.rows)} rows instead of ${rowsText(left.rows)}`);
  }
  if (measured && left.loops !== null && right.loops !== null && isFar(left.loops, right.loops)) {
    says.push(`Ran ${rowsText(right.loops)} times instead of ${rowsText(left.loops)}`);
  }
  if (measured && left.time !== null && right.time !== null) {
    const [low, high] = [Math.min(left.time, right.time), Math.max(left.time, right.time)];
    if (high >= SHORT && high >= low * FAR) {
      says.push(`Took ${timeText(right.time)} instead of ${timeText(left.time)}`);
    }
  }
  const { weight } = plans.left;
  if (weight !== null && weight === plans.right.weight) {
    const [before, now] = [left.share ?? 0, right.share ?? 0];
    if (Math.abs(now - before) >= POINTS) {
      says.push(`${shareText(now)} of the ${weight} instead of ${shareText(before)}`);
    }
  }
  return says;
}

/**
 * The steps of both sides that are the same one: by table where they read one, or else by name.
 * Several alike only go together when there are as many on each side.
 */
function twins(left: readonly Line[], right: readonly Line[]): Map<Line, Line> {
  const found = new Map<Line, Line>();
  const taken = new Set<Line>();
  const match = (name: (line: Line) => string | null): void => {
    const group = (lines: readonly Line[], used: { has(line: Line): boolean }) =>
      Map.groupBy(
        lines.filter((line) => !used.has(line) && name(line) !== null),
        name,
      );
    const others = group(right, taken);
    for (const [key, own] of group(left, found)) {
      const same = others.get(key) ?? [];
      if (same.length === own.length) {
        for (const [index, line] of own.entries()) {
          const twin = same[index];
          if (twin) {
            found.set(line, twin);
            taken.add(twin);
          }
        }
      }
    }
  };
  // With its alias first, which tells two readings of a table apart.
  match(({ step: { reads, target } }) => reads && JSON.stringify([reads.table, target]));
  match(({ step: { reads } }) => reads && reads.table);
  // At the same place first: a plan often has several sorts.
  match(({ step, path }) => (step.reads ? null : JSON.stringify([title(step), path])));
  match(({ step }) => (step.reads ? null : title(step)));
  return found;
}

/** Those that read a table another way come first, and those of one side only last. */
export function changesOf(left: Plan, right: Plan): Change[] {
  const [before, after] = [left, right].map(({ steps }) => linesOf(steps, new Set())) as [
    Line[],
    Line[],
  ];
  const pairs = twins(before, after);
  const matched = new Set(pairs.values());
  const first: Change[] = [];
  const next: Change[] = [];
  const last: Change[] = [];
  const nameOf = (step: PlanStep): string => step.reads?.table ?? title(step);
  for (const line of before) {
    const twin = pairs.get(line);
    if (!twin) {
      const says = ["Only on the left"];
      last.push({ left: line.path, right: null, title: title(line.step), says });
      continue;
    }
    const says = differences(line.step, twin.step, { left, right });
    if (says.length > 0) {
      const read = [line.step, twin.step].map(({ reads }) => reads && way(reads)[0]);
      const change = { left: line.path, right: twin.path, title: nameOf(twin.step), says };
      (read[0] === read[1] ? next : first).push(change);
    }
  }
  for (const { step, path } of after.filter((line) => !matched.has(line))) {
    last.push({ left: null, right: path, title: title(step), says: ["Only on the right"] });
  }
  return [...first, ...next, ...last];
}

/** The step of the other side, for the one at `path`. */
export function twinOf(left: Plan, right: Plan, side: Side, path: string): string | undefined {
  const pairs = twins(linesOf(left.steps, new Set()), linesOf(right.steps, new Set()));
  for (const [one, other] of pairs) {
    if ((side === "left" ? one : other).path === path) {
      return (side === "left" ? other : one).path;
    }
  }
  return undefined;
}

/** The cost of the whole statement, as the server guessed it. Two servers may count it differently. */
export function wholeCost({ product, left, right, sameConnection }: PlanPair): string {
  const [before, now] = [left, right].map(({ plan: { steps } }) =>
    steps.length === 1 ? steps[0]?.cost : null,
  );
  if (!sameConnection || before == null || now == null) {
    return "";
  }
  return before === now
    ? `${product} estimates the same cost for both: ${String(now)}.`
    : `${product} estimates the whole cost at ${String(now)} instead of ${String(before)}.`;
}

/** What makes the two plans hard to compare. Nothing here is an error. */
export function warnings({ left, right, sameConnection, sameValues }: PlanPair): string[] {
  const { measured } = left.plan;
  const sameSql = left.sql === right.sql;
  return [
    sameSql ? "" : "The two statements are not the same.",
    sameSql && !sameValues ? "The two plans were made with other parameters." : "",
    sameConnection
      ? ""
      : "The two plans come from two connections, which may not hold the same data or settings.",
    measured === right.plan.measured
      ? ""
      : `The ${measured ? "left" : "right"} plan is measured and the other one estimated: times, counted rows and shares are not compared.`,
  ].filter((text) => text !== "");
}
