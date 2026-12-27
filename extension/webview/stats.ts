// What the dashboard says about the answers of the server. No page here: this is tested alone.

import type { Exploration, Part } from "../src/messages.ts";

type Explored = Exploration["columns"][number];

export interface Bin {
  low: string;
  high: string;
  count: number;
  /** SQL that finds its rows. */
  filter: string | null;
}

export interface Frequent {
  text: string;
  count: number;
  filter: string | null;
}

/** What was found in a column. */
export interface Stats {
  rows: number;
  filled: number;
  /** Undefined when the values of this type are not compared. */
  distinct: number | undefined;
  min: string | undefined;
  max: string | undefined;
  mean: string | undefined;
  bins: Bin[];
  values: Frequent[];
  /** Only where a value says its type: `missing`, `null` and the types. */
  types: Frequent[];
  empty: number;
}

export function statsOf(parts: Part[]): Stats {
  const of = (name: string): Part[] => parts.filter(([part]) => part === name);
  const count = (name: string): number | undefined => {
    const part = of(name)[0];
    return part && Number(part[3]);
  };
  const value = (name: string): string | undefined => of(name)[0]?.[1] ?? undefined;
  const frequent = (name: string): Frequent[] =>
    of(name).map(([, text, , n, filter]) => ({ text: text ?? "", count: Number(n), filter }));
  return {
    rows: count("rows") ?? 0,
    filled: count("filled") ?? 0,
    distinct: count("distinct"),
    min: value("min"),
    max: value("max"),
    mean: value("mean"),
    bins: of("bin").map(([, low, high, n, filter]) => ({
      low: low ?? "",
      high: high ?? "",
      count: Number(n),
      filter,
    })),
    values: frequent("value"),
    types: frequent("type"),
    empty: count("empty") ?? 0,
  };
}

/** Few enough to be shown one by one, even when they are numbers. */
const FEW = 12;

/** What tells the most about a column at a glance. */
export function lookOf({ measure }: Explored, stats: Stats): "bins" | "values" | "none" {
  const { bins, distinct = 0 } = stats;
  if (bins.length > 1 && (measure === "time" || distinct > FEW)) {
    return "bins";
  }
  return hasFrequent(stats) ? "values" : "none";
}

/** Some values are worth a list: they are few, or one comes back at least once in 100 rows. */
export function hasFrequent({ values, distinct = 0, filled }: Stats): boolean {
  const [top] = values;
  return top !== undefined && (distinct <= FEW || (top.count > 1 && top.count >= filled / 100));
}

const whole = new Intl.NumberFormat("en-US");
const rounded = new Intl.NumberFormat("en-US", { maximumSignificantDigits: 5 });
const compact = new Intl.NumberFormat("en-US", {
  notation: "compact",
  maximumSignificantDigits: 3,
});

export const short = (count: number): string => compact.format(count);

/** `<0.1%` rather than 0%: there are some. The same at the other end. */
export function share(count: number, total: number): string {
  const percent = total === 0 ? 0 : (100 * count) / total;
  if (percent > 0 && percent < 0.1) {
    return "<0.1%";
  }
  if (percent < 100 && percent > 99.9) {
    return ">99.9%";
  }
  return `${percent.toFixed(percent < 10 ? 1 : 0).replace(/\.0$/, "")}%`;
}

/** What a field is when it is not one type of value everywhere: `missing 88% · empty 1%`. */
export function makeup({ rows, types, empty }: Stats): string {
  const isGap = ({ text }: Frequent): boolean => text === "missing" || text === "null";
  const kinds = types.filter((type) => !isGap(type));
  const parts = [
    ...types.filter(isGap),
    ...(empty > 0 ? [{ text: "empty", count: empty }] : []),
    ...(kinds.length > 1 ? kinds : []),
  ];
  return parts.map(({ text, count }) => `${text} ${share(count, rows)}`).join(" · ");
}

/** A bound or a value of the column, short enough for a label. */
export function label({ measure }: Explored, text: string): string {
  if (measure === "time") {
    // Midnight says nothing more than the day.
    return text.replace(/ 00:00:00(\.0+)?([+-]\d\d(:?\d\d)?)?$/, "");
  }
  if (measure !== "number") {
    return text;
  }
  if (/^-?\d+$/.test(text)) {
    return text.length > 20
      ? Number(text).toExponential(3).replace("e+", "e")
      : whole.format(BigInt(text));
  }
  const value = Number(text);
  if (!Number.isFinite(value)) {
    return text;
  }
  const size = Math.abs(value);
  return size >= 1e15 || (size > 0 && size < 1e-4)
    ? value.toExponential(3).replace("e+", "e")
    : rounded.format(value);
}

/** In words, what the numbers cover. `rows` is how many were read, once known. */
export function coverage(
  { scope, total }: Exploration,
  rows: number,
  filtered: boolean,
): { text: string; partial: boolean } {
  const count = whole.format(rows);
  const noun = rows === 1 ? "row" : "rows";
  const matching = filtered ? " that match the filter" : "";
  const outOf = total === null ? "" : `, out of about ${short(total)}`;
  if (scope.type === "sample") {
    const text = filtered
      ? `Sample: ${count} matching ${noun} among about ${short(scope.rows)} read at random${outOf}`
      : `Sample: ${count} ${noun} read at random${outOf}`;
    return { text, partial: true };
  }
  if (scope.type === "among") {
    const read = `the first ${short(scope.rows)} rows${outOf}`;
    return {
      text: `${count} matching ${noun} among ${read}: there may be others further`,
      partial: true,
    };
  }
  // Fewer than asked: there are no others.
  if (scope.type === "first" && rows >= scope.rows) {
    return {
      text: `Only the first ${count} ${noun}${matching}${outOf}: the others may look different`,
      partial: true,
    };
  }
  return { text: `All ${count} ${noun}${matching}`, partial: false };
}

export interface Finding {
  text: string;
  /** The column whose chart shows it. */
  column?: number;
}

/** What stands out, at most one of each kind: a peak, a breakdown and a correlation. */
export function findings(columns: Explored[], stats: Stats[], last: Part[]): Finding[] {
  const found: Finding[] = [];
  // Among a handful of rows, anything looks like a pattern.
  if ((stats.find(Boolean)?.rows ?? 0) < 30) {
    return found;
  }

  const time = columns.findIndex(({ measure }, i) => measure === "time" && stats[i]?.bins.length);
  const [timed, periods] = [columns[time], stats[time]];
  if (timed && periods && periods.bins.length >= 5) {
    const top = periods.bins.reduce((a, b) => (b.count > a.count ? b : a));
    const inside = periods.bins.reduce((sum, { count }) => sum + count, 0);
    const times = (top.count * periods.bins.length) / inside;
    if (times >= 2) {
      const from = `${label(timed, top.low)} to ${label(timed, top.high)}`;
      const text = `${timed.name} peaks from ${from}: ${share(top.count, periods.rows)} of the rows, ${times.toFixed(1)} times the average`;
      found.push({ text, column: time });
    }
  }

  // The value that takes the most room, where it takes clearly more than an equal part.
  let [best, most] = [-1, 0];
  stats.forEach(({ rows, distinct = 0, values }, i) => {
    const part = (values[0]?.count ?? 0) / rows;
    const uneven = distinct >= 2 && distinct <= 50 && part * distinct >= 1.5;
    if (columns[i]?.measure === "value" && uneven && part > most) {
      [best, most] = [i, part];
    }
  });
  const [split, top] = [columns[best], stats[best]?.values[0]];
  if (split && top) {
    const text = `${share(most, 1)} of the rows have “${top.text}” in ${split.name}`;
    found.push({ text, column: best });
  }

  const pair = last.find(([part]) => part === "correlation");
  const strength = Number(pair?.[3]);
  if (pair && Math.abs(strength) >= 0.5) {
    const [, a, b] = pair;
    const how = strength > 0 ? "rises" : "falls";
    const text = `${b ?? ""} ${how} when ${a ?? ""} rises: correlation ${strength.toFixed(2)}`;
    found.push({ text });
  }
  return found;
}
