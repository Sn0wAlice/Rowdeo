// The words of the activity page, and what the user reads before a session ends. No page here.

import type {
  Activity,
  ActivityEnd,
  ActivityFigure,
  ActivityLink,
  ActivitySession,
  EndReview,
  Language,
} from "../src/messages.ts";
import { sizeOf } from "./indexing.ts";

/** What the server lists: some only have statements. */
export function nounOf(language: Language, ends: ActivityEnd[]): "session" | "query" | "operation" {
  if (language === "mongodb") {
    return "operation";
  }
  return ends.length > 0 && !ends.includes("session") ? "query" : "session";
}

/** In two units at most. */
export function lasting(seconds: number): string {
  const units: [number, string][] = [
    [86_400, "d"],
    [3600, "h"],
    [60, "min"],
    [1, "s"],
  ];
  const at = units.findIndex(([size]) => seconds >= size);
  if (at < 0) {
    return "less than 1 s";
  }
  const [size, name] = units[at] ?? [1, "s"];
  const main = `${String(Math.floor(seconds / size))} ${name}`;
  const [small, smallName] = units[at + 1] ?? [0, ""];
  const rest = small > 0 ? Math.floor((seconds % size) / small) : 0;
  return rest > 0 ? `${main} ${String(rest)} ${smallName}` : main;
}

const LOCK = /^(Lock:|Waiting for .*lock|a (row )?lock$)/i;

export type Group = "waiting" | "running" | "open" | "idle" | "hidden";

export const GROUPS: Record<Group, { title: string; open: boolean }> = {
  waiting: { title: "Waiting for a lock", open: true },
  running: { title: "Running", open: true },
  open: { title: "Doing nothing, with a transaction open", open: true },
  idle: { title: "Idle", open: false },
  hidden: { title: "Hidden from this account", open: false },
};

function groupOf(session: ActivitySession, { locks }: Activity): Group {
  const waits =
    (locks ?? []).some(({ waiting }) => waiting === session.id) || LOCK.test(session.waits ?? "");
  return waits ? "waiting" : session.state;
}

/** The longest first: they are the ones that matter. */
export function grouped(activity: Activity): [Group, ActivitySession[]][] {
  const groups = Object.keys(GROUPS) as Group[];
  return groups
    .map((group): [Group, ActivitySession[]] => [
      group,
      activity.sessions
        .filter((session) => groupOf(session, activity) === group)
        .sort((a, b) => (b.seconds ?? -1) - (a.seconds ?? -1)),
    ])
    .filter(([, sessions]) => sessions.length > 0);
}

/** Who it is, in a few words. */
export function whoOf({ user, database, application }: ActivitySession): string {
  const who = [user, database].filter((part) => part !== null).join(" on ") || "Unknown";
  return application === null ? who : `${who}, with ${application}`;
}

export function nameOf(session: ActivitySession): string {
  return `${session.id}: ${session.user ?? "unknown"}`;
}

/** What it does, and for how long. */
export function doing({ state, seconds, transaction }: ActivitySession): string {
  const time = seconds === null ? "" : ` for ${lasting(seconds)}`;
  const open = transaction === null ? "" : `, transaction open for ${lasting(transaction)}`;
  switch (state) {
    case "running":
      return `Running${time}${open}`;
    case "open":
      return `Does nothing${time}${open}`;
    case "idle":
      return `Idle${time}`;
    case "hidden":
      return "Hidden from this account";
  }
}

function several(count: number, noun: string): string {
  const plural = noun === "query" ? "queries" : `${noun}s`;
  return `${count.toLocaleString("en-US")} ${count === 1 ? noun : plural}`;
}

/** Who is in its way, then whom it holds up. */
export function waiting(session: ActivitySession, { locks, sessions }: Activity): string[] {
  const said = (locks ?? []).flatMap(({ waiting: id, by, on, mode }) => {
    if (id !== session.id) {
      return [];
    }
    const holders = by.map((holder) => {
      const found = sessions.find((one) => one.id === holder);
      return found ? nameOf(found) : holder;
    });
    const what = [on, mode === null ? null : `(${mode})`].filter((part) => part !== null);
    const from = holders.length > 0 ? `, held by ${holders.join(" and ")}` : "";
    return [`Waits for ${what.join(" ") || "a lock"}${from}`];
  });
  const held = new Set(
    (locks ?? []).filter(({ by }) => by.includes(session.id)).map(({ waiting: id }) => id),
  ).size;
  return [
    ...said,
    ...(said.length === 0 && session.waits !== null ? [`Waits: ${session.waits}`] : []),
    ...(held > 0 ? [`Holds up ${several(held, "other")}`] : []),
  ];
}

export function summary(activity: Activity, noun: string): [string, ...string[]] {
  const counts = new Map(grouped(activity).map(([group, { length }]) => [group, length]));
  const count = (group: Group, words: string): string[] => {
    const found = counts.get(group) ?? 0;
    return found > 0 ? [`${found.toLocaleString("en-US")} ${words}`] : [];
  };
  return [
    several(activity.sessions.length, noun),
    ...count("waiting", "waiting for a lock"),
    ...count("running", "running"),
    ...count("open", "with a transaction open"),
  ];
}

function amount(value: number, unit: ActivityFigure["unit"]): string {
  switch (unit) {
    case "bytes":
    case "totalBytes":
      return sizeOf(value);
    case "percent":
      return `${value.toFixed(1)}%`;
    case "seconds":
      return lasting(value);
    case "count":
    case "total":
      return Math.round(value).toLocaleString("en-US");
  }
}

/**
 * The figure, and what puts it in its place. A total alone says little: `before` was read
 * `elapsed` seconds ago, and gives its speed.
 */
export function figureText(
  figure: ActivityFigure,
  before: ActivityFigure | undefined,
  elapsed: number,
): { value: string; hint: string } {
  const { value, unit, limit } = figure;
  if (unit !== "total" && unit !== "totalBytes") {
    return { value: amount(value, unit), hint: limit === null ? "" : `of ${amount(limit, unit)}` };
  }
  const total = amount(value, unit);
  // The counters start again with the server.
  if (!before || elapsed <= 0 || before.value > value) {
    return { value: total, hint: "in all" };
  }
  const speed = (value - before.value) / elapsed;
  const shown =
    unit === "total" && speed > 0 && speed < 10
      ? speed.toLocaleString("en-US", { maximumFractionDigits: 2 })
      : amount(speed, unit);
  return { value: `${shown}/s`, hint: `${total} in all` };
}

export function linkFacts({ state, seconds, bytes }: ActivityLink): string {
  return [
    ...(state === null ? [] : [state]),
    ...(seconds === null ? [] : [seconds < 1 ? "up to date" : `${lasting(seconds)} late`]),
    ...(bytes === null || bytes === 0 ? [] : [`${sizeOf(bytes)} behind`]),
  ].join(" · ");
}

/** In the confirmation, a longer one hides the rest. */
const LONGEST = 400;

export function titleOf(end: ActivityEnd, noun: string): string {
  const name = noun.replace(/^./, (letter) => letter.toUpperCase());
  return end === "session" ? `End ${name}` : `Stop ${noun === "session" ? "Statement" : name}`;
}

/** The exact statement is always the last part. */
export function question(
  { session, sql, notes }: EndReview,
  end: ActivityEnd,
  { connection, noun }: { connection: string; noun: string },
): { message: string; detail: string; button: string } {
  const text = session.statement ?? "";
  const statement = text.length > LONGEST ? `${text.slice(0, LONGEST)}…` : text;
  const what =
    end === "session"
      ? `End the session ${session.id}`
      : `Stop ${noun === "session" ? "what the session" : `the ${noun}`} ${session.id}${noun === "session" ? " runs" : ""}`;
  const lost =
    end === "session"
      ? "Its connection is closed. What it runs stops, and its open transaction is undone. This cannot be undone."
      : `It stops before its end${noun === "session" ? ", and the session stays" : ""}. This cannot be undone.`;
  const where = [
    `Connection: ${connection}`,
    `Who: ${whoOf(session)}${session.client === null ? "" : `, from ${session.client}`}`,
    `Now: ${doing(session)}`,
  ].join("\n");
  const label = session.state === "running" ? "It runs" : "Its last statement";
  return {
    message: `${what}?`,
    detail: [
      where,
      ...(statement === "" ? [] : [`${label}:\n${statement}`]),
      lost,
      ...notes,
      sql,
    ].join("\n\n"),
    button: titleOf(end, noun),
  };
}

export function done(end: ActivityEnd, id: string, noun: string, connection: string): string {
  const what =
    end === "session"
      ? "to end the session"
      : `to stop the ${noun === "session" ? "statement of session" : noun}`;
  return `Asked ${connection} ${what} ${id}.`;
}
