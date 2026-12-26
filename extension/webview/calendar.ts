// Where the days of a calendar go, as in the ones that show activity. No page here.

import type { Group } from "./chart.ts";

const DAY = 86_400_000;
/** A year and the week it started in. */
const WEEKS = 53;
const MAX_STRIPS = 10;

export interface Day {
  /** As in "Mon, Jan 1, 2024". */
  name: string;
  /** In the groups, when there are rows that day. */
  group: number | undefined;
  /** How dark: 0 to 4. */
  level: number;
  /** Its strip of a year, from the top, then its week from the left, and its day from Monday. */
  at: number;
  week: number;
  weekday: number;
  /** To write above the week, when a month starts there. */
  month: string;
}

export interface Calendar {
  days: Day[];
  strips: number;
  /** The most that a strip has. */
  weeks: number;
  /** The first day drawn, when there are older ones. */
  since: string;
}

const words = (options: Intl.DateTimeFormatOptions): Intl.DateTimeFormat =>
  new Intl.DateTimeFormat("en-US", { ...options, timeZone: "UTC" });
const dayName = words({ weekday: "short", month: "short", day: "numeric", year: "numeric" });
const monthName = words({ month: "short" });

/** `groups` has one group per day at most, at midnight, in the order of time. */
export function calendarOf(groups: Group[]): Calendar {
  const dayOf = ({ at }: Group): number => Math.floor(at / DAY);
  // The first day of 1970 was a Thursday.
  const weekOf = (day: number): number => Math.floor((day + 3) / 7);
  const byDay = new Map(groups.map((group, index) => [dayOf(group), index]));
  const [oldest, last] = [groups[0], groups.at(-1)].map((group) => (group ? dayOf(group) : 0));
  const lastWeek = weekOf(last ?? 0);
  const limit = (lastWeek - WEEKS * MAX_STRIPS + 1) * 7 - 3;
  const first = Math.max(oldest ?? 0, limit);
  const count = lastWeek - weekOf(first) + 1;
  const strips = Math.ceil(count / WEEKS);
  // Alone, a strip starts with its first week.
  const weeks = Math.min(count, WEEKS);
  let most = 0;
  for (const group of groups) {
    most = Math.max(most, dayOf(group) >= first ? (group.values[0]?.size ?? 0) : 0);
  }
  const days: Day[] = [];
  let written: Day | undefined;
  for (let day = first; day <= (last ?? 0); day++) {
    const back = lastWeek - weekOf(day);
    const at = strips - 1 - Math.floor(back / WEEKS);
    const week = weeks - 1 - (back % WEEKS);
    const group = byDay.get(day);
    const size = groups[group ?? -1]?.values[0]?.size ?? 0;
    const date = new Date(day * DAY);
    const made: Day = {
      name: dayName.format(date),
      group,
      level: size > 0 ? Math.ceil((4 * size) / most) : 0,
      at,
      week,
      weekday: (((day + 3) % 7) + 7) % 7,
      month: "",
    };
    const starts = written?.at !== at;
    // Two names next to each other need room, more when the first one has a year.
    const room = written && written.month.length > 3 ? 4 : 2;
    if (starts || (date.getUTCDate() === 1 && week - (written?.week ?? 0) > room)) {
      const year = starts || date.getUTCMonth() === 0 ? ` ${String(date.getUTCFullYear())}` : "";
      made.month = monthName.format(date) + year;
      written = made;
    }
    days.push(made);
  }
  const since = (oldest ?? 0) < first ? (days[0]?.name ?? "") : "";
  return { days, strips, weeks, since };
}
