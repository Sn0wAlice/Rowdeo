// What the user reads before an action on a whole table or view. Nothing of VS Code here.

import type { Action, ActionReview, Language, Node } from "./messages.ts";

export interface Subject {
  kind: Node["kind"];
  /** The last one is its name. */
  path: string[];
  /** As in the tree: often its size. */
  detail: string | null;
  connection: string;
  language: Language;
}

const VERBS = { rename: "Rename", empty: "Empty", drop: "Drop" };
const DONE = { rename: "Renamed", empty: "Emptied", drop: "Dropped" };

/** What the database calls it. */
function kindOf({ kind, language }: Subject): string {
  if (kind === "materializedView") {
    return "materialized view";
  }
  return kind === "table" && language === "mongodb" ? "collection" : kind;
}

export function nameOf({ path }: Subject): string {
  return path.at(-1) ?? "";
}

export function titleOf(type: Action["type"], subject: Subject): string {
  const kind = kindOf(subject).replaceAll(/\b[a-z]/g, (letter) => letter.toUpperCase());
  return `${VERBS[type]} ${kind}`;
}

function lost(action: Action, { kind, language }: Subject): string[] {
  const rows = language === "mongodb" ? "documents" : "rows";
  switch (action.type) {
    case "rename":
      return [];
    case "empty":
      return [`All its ${rows} are deleted. This cannot be undone.`];
    case "drop":
      return [
        kind === "view"
          ? "This cannot be undone."
          : `It is deleted with all its ${rows}. This cannot be undone.`,
      ];
  }
}

/** The exact statement is always the last part. */
export function question(
  action: Action,
  subject: Subject,
  { sql, notes }: Pick<ActionReview, "sql" | "notes">,
): { message: string; detail: string; button: string } {
  const to = action.type === "rename" ? ` to “${action.name}”` : "";
  const place = subject.path.slice(0, -1).join(" › ");
  const where = [
    `Connection: ${subject.connection}`,
    ...(place ? [`In: ${place}`] : []),
    ...(subject.detail ? [`Size: ${subject.detail}`] : []),
  ].join("\n");
  return {
    message: `${VERBS[action.type]} the ${kindOf(subject)} “${nameOf(subject)}”${to}?`,
    detail: [where, ...lost(action, subject), ...notes, sql].join("\n\n"),
    button: titleOf(action.type, subject),
  };
}

export function done(action: Action, subject: Subject): string {
  const to = action.type === "rename" ? ` to “${action.name}”` : "";
  return `${DONE[action.type]} “${nameOf(subject)}”${to} on ${subject.connection}.`;
}
