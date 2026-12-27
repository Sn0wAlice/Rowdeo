// The filters of the columns, and how they go in the WHERE field. No page and no SQL here: the
// driver writes the conditions, and this is tested alone.

import type { FilterColumn, Language, Test } from "../src/messages.ts";

/** Days counted from today, both included. */
const PERIODS = {
  today: { label: "Today", from: 0, to: 0 },
  yesterday: { label: "Yesterday", from: -1, to: -1 },
  week: { label: "Last 7 days", from: -6, to: 0 },
  month: { label: "Last 30 days", from: -29, to: 0 },
  year: { label: "Last 365 days", from: -364, to: 0 },
};
type Period = keyof typeof PERIODS;

export type Choice =
  Period | "equal" | "different" | "contains" | "between" | "dates" | "null" | "filled";

/** What the form of a column says. */
export interface Answer {
  choice: Choice;
  /** The value, or the start. */
  first: string;
  /** The end. */
  second: string;
}

/** What a column can be filtered by. */
export function choicesOf(
  { measure, equals, contains }: FilterColumn,
  days: boolean,
): { choice: Choice; label: string }[] {
  const periods = Object.entries(PERIODS).map(([choice, { label }]) => ({
    choice: choice as Period,
    label,
  }));
  return [
    ...(measure === "time" && days ? periods : []),
    ...(measure === "time" ? [{ choice: "dates" as const, label: "Between two days" }] : []),
    ...(equals
      ? [
          { choice: "equal" as const, label: "Is" },
          { choice: "different" as const, label: "Is not" },
        ]
      : []),
    ...(measure === "number" ? [{ choice: "between" as const, label: "Is between" }] : []),
    // Pieces of numbers and dates mean little.
    ...(contains && (measure === "value" || measure === "other")
      ? [{ choice: "contains" as const, label: "Contains" }]
      : []),
    { choice: "null", label: "Is NULL" },
    { choice: "filled", label: "Is not NULL" },
  ];
}

/** How many fields a choice needs. */
export const fieldsOf = (choice: Choice): 0 | 1 | 2 =>
  choice === "between" || choice === "dates"
    ? 2
    : choice === "equal" || choice === "different" || choice === "contains"
      ? 1
      : 0;

/** `2024-03-01` after `2024-02-29`. */
function nextDay(day: string): string {
  const date = new Date(`${day}T00:00:00Z`);
  date.setUTCDate(date.getUTCDate() + 1);
  return date.toISOString().slice(0, 10);
}

export function testOf({ choice, first, second }: Answer): Test {
  const orNull = (text: string): string | null => (text === "" ? null : text);
  switch (choice) {
    case "equal":
    case "different":
      return { type: choice, value: first };
    case "contains":
      return { type: "contains", text: first };
    case "between":
      return { type: "between", from: orNull(first), to: orNull(second) };
    case "dates":
      return {
        type: "period",
        from: orNull(first),
        before: second === "" ? null : nextDay(second),
      };
    case "null":
    case "filled":
      return { type: choice };
    default: {
      const { from, to } = PERIODS[choice];
      return { type: "days", from, before: to + 1 };
    }
  }
}

interface Condition {
  answer: Answer;
  sql: string;
}

/**
 * The text of the WHERE field is what counts: the user can write anything there. As long as it is
 * the one that was made here, the filter of each column can be changed and removed.
 */
export class Where {
  /** What the user wrote, or what came from somewhere else. */
  #base = "";
  #conditions = new Map<string, Condition>();
  /** Objects of MongoDB are joined in another way than SQL. */
  language: Language = "sql";

  get text(): string {
    const conditions = [...this.#conditions.values()].map(({ sql }) => sql);
    if (conditions.length === 0) {
      return this.#base;
    }
    // ponytail: on one line, like the filters of Explore, so a comment at the end hides what
    // follows. The server then reports the open parenthesis.
    if (this.language === "mongodb") {
      const all = this.#base.trim() === "" ? conditions : [this.#base.trim(), ...conditions];
      return all.length === 1 ? (all[0] ?? "") : `{ $and: [${all.join(", ")}] }`;
    }
    const base = this.#base.trim() === "" ? [] : [`(${this.#base})`];
    return [...base, ...conditions].join(" AND ");
  }

  #read(text: string): void {
    if (text !== this.text) {
      this.#base = text;
      this.#conditions.clear();
    }
  }

  /** The columns that have a filter in this text. */
  columns(text: string): string[] {
    return text === this.text ? [...this.#conditions.keys()] : [];
  }

  answer(text: string, column: string): Answer | undefined {
    return text === this.text ? this.#conditions.get(column)?.answer : undefined;
  }

  /** The text with another filter for this column. */
  with(text: string, column: string, condition: Condition | undefined): string {
    this.#read(text);
    if (condition) {
      this.#conditions.set(column, condition);
    } else {
      this.#conditions.delete(column);
    }
    return this.text;
  }
}
