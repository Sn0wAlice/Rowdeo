// What the page of the migrations says, in words.

import type { Migration, MigrationHistory, MigrationState } from "../src/messages.ts";

export const TOOLS: Record<MigrationHistory["tool"], { name: string; hint: string }> = {
  flyway: {
    name: "Flyway",
    hint: "Where the database can undo a migration that fails, Flyway writes no failure: it is still pending. Read with the usual settings of Flyway: V, R and B files that end with .sql.",
  },
  prisma: {
    name: "Prisma",
    hint: "Changes made with “prisma db push” are not migrations: they are not here.",
  },
  rails: {
    name: "Rails",
    hint: "Rails writes no failure: a migration that failed is still pending. Nor does it say when one ran, or whether its file changed since.",
  },
};

export type Group = "failed" | "pending" | "look" | "others" | "applied";

export const GROUPS: Record<Group, { title: string; open: boolean }> = {
  failed: { title: "Failed", open: true },
  pending: { title: "Pending", open: true },
  look: { title: "Not the same as the files", open: true },
  others: { title: "Left out", open: false },
  applied: { title: "Applied", open: false },
};

/** What each state is, and what to know of it. */
const STATES: Record<MigrationState, { group: Group; says: string }> = {
  applied: { group: "applied", says: "" },
  unchecked: {
    group: "applied",
    says: "Rowdeo cannot tell whether its file changed: it is not SQL, or has placeholders.",
  },
  pending: { group: "pending", says: "" },
  again: { group: "pending", says: "It ran, and its file changed since: it will run again." },
  failed: { group: "failed", says: "What it did before the error may still be there." },
  unfinished: {
    group: "failed",
    says: "It started, and no end was written: it is still running, or was stopped.",
  },
  changed: { group: "look", says: "Its file changed after it ran." },
  missing: { group: "look", says: "It ran, and has no file here: deleted, or on another branch." },
  skipped: {
    group: "others",
    says: "It never ran, and a later one did: Flyway leaves it out, unless outOfOrder is set.",
  },
  covered: { group: "others", says: "The baseline stands for it: Flyway does not run it." },
  rolledBack: { group: "others", says: "It failed, then was marked as rolled back." },
  undone: { group: "others", says: "It ran, then was undone." },
  deleted: { group: "others", says: "It ran, then “flyway repair” marked it as deleted." },
};

export const says = ({ state }: Migration): string => STATES[state].says;

/** Those of one group, with their place among all. The last that ran comes first. */
export function grouped(migrations: Migration[], group: Group): [number, Migration][] {
  const found = [...migrations.entries()].filter(([, { state }]) => STATES[state].group === group);
  return group === "applied" ? found.reverse() : found;
}

export const nameOf = ({ version, name }: Migration): string =>
  [version, name].filter((part) => part !== null && part !== "").join(" · ");

/** SQLite may keep a date as a number of milliseconds. */
export function dateOf(at: string | null): string {
  if (at === null || !/^\d{12,14}$/.test(at)) {
    return at ?? "";
  }
  return `${new Date(Number(at)).toISOString().slice(0, 19).replace("T", " ")} UTC`;
}

/** `1 failed`, `2 pending`: what matters first. Without files, pending ones are not known. */
export function summary({ migrations, files }: MigrationHistory): string[] {
  const count = (group: Group): number => grouped(migrations, group).length;
  const [failed, pending, look] = [count("failed"), count("pending"), count("look")];
  const number = (value: number): string => value.toLocaleString("en-US");
  return [
    ...(failed > 0 ? [`${number(failed)} failed`] : []),
    ...(files ? [pending > 0 ? `${number(pending)} pending` : "Nothing pending"] : []),
    ...(look > 0 ? [`${number(look)} not the same as the files`] : []),
    `${number(count("applied"))} applied`,
  ];
}

/** What it was compared with, and what that leaves out. */
export function compared(
  { tool, files }: MigrationHistory,
  folders: string[] | undefined,
  several: number,
): { text: string; warning: boolean } {
  const { name } = TOOLS[tool];
  if (files === null || !folders) {
    const why =
      several > 1
        ? `The project has ${several.toLocaleString("en-US")} folders of ${name} migrations. Choose the one of this database.`
        : `Rowdeo found no ${name} migrations in the project. Choose their folder.`;
    return {
      text: `Pending ones are not known.\n${why}`,
      warning: true,
    };
  }
  const place = folders.join(", ");
  if (files === 0) {
    return {
      text: `Pending ones are not known.\nThere is no ${name} migration in ${place}.`,
      warning: true,
    };
  }
  const count = `${files.toLocaleString("en-US")} ${files === 1 ? "file" : "files"}`;
  return { text: `Compared with ${count} in ${place}`, warning: false };
}
