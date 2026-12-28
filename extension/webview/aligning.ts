// What the comparison of two schemas says, and the script that it writes. Drawn by `structure.ts`.

import type { Aligned, Language, StructureDifference, UnlikeTable } from "../src/messages.ts";

const KINDS: Record<StructureDifference["what"], string> = {
  column: "Column",
  options: "Options of the table",
  primary: "Primary key",
  unique: "Unique key",
  foreign: "Foreign key",
  check: "Check",
  index: "Index",
};

export const count = (number: number, one: string, many: string): string =>
  `${number.toLocaleString("en-US")} ${number === 1 ? one : many}`;

export const titleOf = ({ what, name }: StructureDifference): string =>
  [KINDS[what], name].filter(Boolean).join(" ");

/** What happens to the target if this one is chosen. */
export function verbOf({ source, target }: StructureDifference): string {
  if (source === null) {
    return "Remove";
  }
  return target === null ? "Add" : "Change";
}

/** What only the target has stays, unless the user says otherwise. */
export const chosenFirst = (differences: StructureDifference[]): number[] =>
  [...differences.entries()]
    .filter(([, { source, reason }]) => source !== null && reason === null)
    .map(([at]) => at);

/** What was found, the first thing to read. */
export function found(tables: UnlikeTable[], extra: string[]): string {
  const unread = tables.filter(({ missing, reason }) => !missing && reason !== null).length;
  const missing = tables.filter((table) => table.missing).length;
  const differ = tables.length - unread - missing;
  const said = [
    [differ, "table differs", "tables differ"],
    [missing, "missing", "missing"],
    [extra.length, "only there", "only there"],
    [unread, "not compared", "not compared"],
  ] as const;
  const words = said
    .filter(([number]) => number > 0)
    .map(([number, one, many]) => count(number, one, many));
  return words.length === 0 ? "No difference found" : words.join(", ");
}

const isSame = (a: string[], b: string[]): boolean =>
  a.length === b.length && a.every((name, index) => name === b[index]);

/** New tables, each one after those that it refers to. In a circle, one of them has to come first. */
export function inOrder<T extends { path: string[]; refers: string[][] }>(tables: T[]): T[] {
  const placed: T[] = [];
  const seen = new Set<T>();
  // Not by recursion: a chain of tables may be long.
  for (const first of tables) {
    const waiting = [first];
    for (let table = waiting.at(-1); table; table = waiting.at(-1)) {
      seen.add(table);
      const { refers } = table;
      const before = tables.find(
        (other) => !seen.has(other) && refers.some((path) => isSame(path, other.path)),
      );
      if (before) {
        waiting.push(before);
        continue;
      }
      waiting.pop();
      if (!placed.includes(table)) {
        placed.push(table);
      }
    }
  }
  return placed;
}

/** Those that are in `paths`. */
export const among = (refers: string[][], paths: string[][]): string[][] =>
  refers.filter((path) => paths.some((other) => isSame(path, other)));

/** What the user reads next to the statements of one table. */
export function notesOf({ notes, leftOut, refers }: Aligned, absent: string[][]): string[] {
  const early = among(refers, absent).map((path) => `“${path.at(-1) ?? ""}”`);
  return [
    ...(early.length > 0
      ? [`It refers to ${early.join(", ")}, which is not there yet: make it first.`]
      : []),
    ...leftOut.map((what) => `Not in this SQL: ${what}`),
    ...notes,
  ];
}

export interface Piece {
  name: string;
  /** Or why there is none. */
  made: Aligned | string;
}

/** Every line is a comment, whatever the names and the words of the server hold. */
const comment = (text: string, language: Language): string =>
  text
    .split(/[\r\n\v\f\u0085\u2028\u2029]+/u)
    .map((line) => `${language === "sql" ? "--" : "//"} ${line}`)
    .join("\n");

/** The statements of several tables, in the order in which they run. */
export function scriptOf(intro: string, pieces: Piece[], language: Language): string {
  const say = (text: string): string => comment(text, language);
  const end = language === "sql" ? ";" : "";
  const parts = pieces.map(({ name, made }) => {
    if (typeof made === "string") {
      return [say(`${name}: nothing written. ${made}`)];
    }
    const { statements, lost, leftOut, notes } = made;
    return [
      say(name),
      ...lost.map((text) => say(`Careful: ${text}`)),
      ...leftOut.map((text) => say(`Left out: ${text}`)),
      ...notes.map(say),
      ...statements.map((sql) => `${sql}${end}`),
    ];
  });
  return `${[[say(intro)], ...parts].map((lines) => lines.join("\n")).join("\n\n")}\n`;
}
