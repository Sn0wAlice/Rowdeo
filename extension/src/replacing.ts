// What the user reads before the text of a procedure or a function is replaced. Nothing of VS Code
// here.

import type { Node } from "./messages.ts";

export type RoutineKind = Extract<Node["kind"], "procedure" | "function">;

export interface Routine {
  kind: RoutineKind;
  /** The last one is its name. */
  path: string[];
  connection: string;
}

export const isRoutine = (kind: Node["kind"]): kind is RoutineKind =>
  kind === "procedure" || kind === "function";

export const nameOf = ({ path }: Pick<Routine, "path">): string => path.at(-1) ?? "";

/** All that runs, in order, as one text to read. */
export const scriptOf = (statements: string[]): string =>
  statements
    .map((sql) => (sql.trimEnd().endsWith(";") ? sql.trimEnd() : `${sql.trimEnd()};`))
    .join("\n\n") + "\n";

export function question(
  routine: Routine,
  notes: string[],
): { message: string; detail: string; button: string } {
  const place = routine.path.slice(0, -1).join(" › ");
  const where = [`Connection: ${routine.connection}`, ...(place ? [`In: ${place}`] : [])];
  return {
    message: `Replace the ${routine.kind} “${nameOf(routine)}”?`,
    detail: [
      where.join("\n"),
      ...notes,
      "What runs is the text on the right of the review, exactly. The one on the left is lost: Rowdeo keeps no copy.",
    ].join("\n\n"),
    button: routine.kind === "procedure" ? "Replace Procedure" : "Replace Function",
  };
}
