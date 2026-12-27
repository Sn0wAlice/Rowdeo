// What a plan says of its steps, in words. The numbers are those of the server: Rowdeo only
// compares them, and never advises.

import type { Plan, PlanStep } from "../src/messages.ts";

/** A step in the order of the screen. */
export interface Line {
  step: PlanStep;
  /** Where it is in the tree, from its root: also its name. */
  path: string;
  level: number;
  /** Among those of the same parent, from 1. */
  position: number;
  siblings: number;
}

/** From how many times too many, or too few, a wrong guess is told. */
const FAR = 10;

const whole = new Intl.NumberFormat("en-US", { maximumFractionDigits: 0 });
const short = new Intl.NumberFormat("en-US", { maximumSignificantDigits: 3 });

export function linesOf(steps: readonly PlanStep[], closed: ReadonlySet<string>): Line[] {
  const lines: Line[] = [];
  const add = (steps: readonly PlanStep[], above: string, level: number): void => {
    for (const [index, step] of steps.entries()) {
      const path = `${above}${String(index)}/`;
      lines.push({ step, path, level, position: index + 1, siblings: steps.length });
      if (!closed.has(path)) {
        add(step.steps, path, level + 1);
      }
    }
  };
  add(steps, "", 1);
  return lines;
}

/** A fraction of a row is an average between several runs. */
export function rowsText(count: number | null): string {
  return count === null ? "" : (count < 100 ? short : whole).format(count);
}

export function timeText(ms: number | null): string {
  if (ms === null) {
    return "";
  }
  if (ms > 0 && ms < 0.001) {
    return "under 0.001 ms";
  }
  return ms < 1000 ? `${short.format(ms)} ms` : `${short.format(ms / 1000)} s`;
}

export function shareText(share: number | null): string {
  if (share === null) {
    return "";
  }
  return share > 0 && share < 0.01 ? "under 1%" : `${String(Math.round(share * 100))}%`;
}

/** The rows that a step gave against the guess that the server made its plan with. */
function guess({ estimated, rows, loops }: PlanStep): string {
  if (estimated === null || rows === null || loops === 0) {
    return "";
  }
  // Servers never guess less than a row, even where they expect none.
  const [guessed, counted] = [Math.max(estimated, 1), Math.max(rows, 1)];
  if (counted / guessed >= FAR) {
    return `${whole.format(counted / guessed)} times more rows than estimated`;
  }
  return guessed / counted >= FAR
    ? `${whole.format(guessed / counted)} times fewer rows than estimated`
    : "";
}

/** What stands out in a step, in words. */
export function notes(step: PlanStep, weight: Plan["weight"]): string[] {
  const most = weight === "time" ? "Takes the most time" : "Costs the most";
  const all = [step.heaviest ? most : "", step.loops === 0 ? "Never ran" : "", guess(step)];
  return all.filter((note) => note !== "");
}

/** Whether the statement ran, said before anything else. */
export function howMade({ measured, writesLeftOut }: Plan): string {
  if (!measured) {
    return "Estimated: the statement did not run";
  }
  return writesLeftOut
    ? "Measured, but the INSERT, UPDATE or DELETE of a statement is not done"
    : "Measured: the statement ran";
}

/** The step to look at first. */
export function heaviest(steps: readonly PlanStep[]): Line | undefined {
  return linesOf(steps, new Set()).find(({ step }) => step.heaviest);
}

export const title = ({ name, target }: PlanStep): string =>
  target === null ? name : `${name} on ${target}`;

/** Where a key leads in the lines on screen, as in the trees of VS Code. */
export function move(
  key: string,
  lines: readonly Line[],
  at: number,
  closed: ReadonlySet<string>,
): { to?: number; toggle?: true } {
  const line = lines[at];
  if (!line) {
    return {};
  }
  const parent = line.step.steps.length > 0;
  const open = parent && !closed.has(line.path);
  switch (key) {
    case "ArrowDown":
      return { to: Math.min(at + 1, lines.length - 1) };
    case "ArrowUp":
      return { to: Math.max(at - 1, 0) };
    case "Home":
      return { to: 0 };
    case "End":
      return { to: lines.length - 1 };
    case "ArrowRight":
      return !parent ? {} : open ? { to: at + 1 } : { toggle: true };
    case "ArrowLeft": {
      if (open) {
        return { toggle: true };
      }
      const above = lines.slice(0, at).findLastIndex(({ level }) => level < line.level);
      return above === -1 ? {} : { to: above };
    }
    case "Enter":
    case " ":
      return parent ? { toggle: true } : {};
    default:
      return {};
  }
}
