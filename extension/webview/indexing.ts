// What the check of the indexes says, in words. It describes, and leaves the choice to the user.

import type { IndexCounters, IndexFinding, IndexFix } from "../src/messages.ts";

export type List = IndexFinding["why"]["type"];

export const LISTS: Record<List, { title: string; hint: string; none: string }> = {
  repeats: {
    title: "Indexes that repeat another one",
    hint: "The server can use the other one instead. Those with an expression or a condition are not compared.",
    none: "None found.",
  },
  unused: {
    title: "Indexes that were never read",
    hint: "On this server, since it counts. A replica has its own counters, and a report that runs once a year may need one of them. Keys, unique indexes and the only index of a foreign key are left out.",
    none: "None found.",
  },
  key: {
    title: "Foreign keys without an index",
    hint: "To delete a row that others may refer to, or to change its key, the server reads the whole table that has the foreign key.",
    none: "None found.",
  },
};

/** Those of one kind, with their place among all. */
export const listed = (findings: IndexFinding[], list: List): [number, IndexFinding][] =>
  [...findings.entries()].filter(([, { why }]) => why.type === list);

const count = (number: number, one: string, many: string): string =>
  `${number.toLocaleString("en-US")} ${number === 1 ? one : many}`;

export const found = (findings: IndexFinding[]): string =>
  findings.length === 0 ? "Nothing found" : count(findings.length, "finding", "findings");

export const indexCount = (number: number): string => count(number, "index", "indexes");

/** The index, or the columns of the key when it has no name. */
export const nameOf = ({ name, columns }: IndexFinding): string => name || columns.join(", ");

export function sizeOf(bytes: number): string {
  const units = ["B", "KB", "MB", "GB", "TB"];
  let [size, unit] = [bytes, 0];
  while (size >= 1024 && unit < units.length - 1) {
    size /= 1024;
    unit += 1;
  }
  return `${size.toFixed(unit === 0 || size >= 10 ? 0 : 1)} ${units[unit] ?? ""}`;
}

const sinceOf = (finding: IndexFinding, counters: IndexCounters): string => {
  const since = finding.since ?? (counters.type === "known" ? counters.since : null);
  return since === null ? "" : ` since ${since}`;
};

function reads(finding: IndexFinding, counters: IndexCounters): string[] {
  const { uses, last } = finding;
  if (uses === null) {
    return [];
  }
  const since = sinceOf(finding, counters);
  return uses === 0
    ? [`never read${since}`]
    : [
        `read ${count(uses, "time", "times")}${since}`,
        ...(last === null ? [] : [`last on ${last}`]),
      ];
}

/** Why it is there, the facts that matter first. */
export function proof(finding: IndexFinding, counters: IndexCounters): string {
  const { why, columns, size } = finding;
  const facts = [...reads(finding, counters), ...(size === null ? [] : [sizeOf(size)])];
  const list = columns.join(", ");
  let first: string;
  switch (why.type) {
    case "repeats": {
      const isSame = why.columns.length === columns.length;
      const others = why.columns.join(", ");
      first = isSame
        ? `(${list}) is also what “${why.other}” has`
        : `(${list}) is how “${why.other}” begins: (${others})`;
      break;
    }
    case "unused":
      first = `(${list})`;
      break;
    case "key":
      first = `No index begins with ${list}`;
      break;
  }
  return [first, ...facts].join(" · ");
}

/** What the counters are worth. */
export function worth(counters: IndexCounters, uncounted: number): string {
  if (counters.type === "unknown") {
    return "";
  }
  const { since, notes } = counters;
  // Without a date for all of them, the driver says why, or each index has its own.
  const start = since === null ? [] : [`Counted since ${since}.`];
  const left =
    uncounted === 0 ? [] : [`${indexCount(uncounted)} without a counter: not judged here.`];
  return [...start, ...notes, ...left].join(" ");
}

export function fixOf({ why, name, columns }: IndexFinding): IndexFix {
  return why.type === "key" ? { type: "add", name: why.index, columns } : { type: "drop", name };
}
