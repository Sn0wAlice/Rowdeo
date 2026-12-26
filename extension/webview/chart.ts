// What a chart draws, from rows as the server wrote them. No page here: this is tested alone.

import type { Value } from "./edits.ts";
import { add, compare, exact, write, type Exact } from "./exact.ts";

export type Shape = "bars" | "lines" | "areas" | "pie" | "points";
export type Kind = "number" | "time" | "text";

/** Instead of a column: the number of the row across, or how many rows there are up. */
export const ROWS = -1;
/** As many as there are colours that everyone can tell apart, in every theme. */
export const MAX_SERIES = 4;

export interface Setup {
  shape: Shape;
  /** Column across, or the one that names bars and slices. */
  x: number;
  /** Columns up. */
  ys: number[];
  largest: boolean;
}

export interface Column {
  name: string;
  kind: Kind;
  /** Different values among the first rows. */
  distinct: number;
}

/** `text` has every digit; `size` is only good to draw. */
export interface Amount {
  text: string;
  size: number;
}

/** What is drawn at one place: a row, or those with the same value across. */
export interface Group {
  label: string;
  /** Where it is across, when that is a number or a time. */
  at: number;
  values: (Amount | undefined)[];
  rows: number;
}

export interface Series {
  names: string[];
  groups: Group[];
  /** Rows with nothing to draw. */
  empty: number;
}

/** Not those that start with 0: a code, a phone number. */
const NUMBER = /^[+-]?((0|[1-9]\d*)(\.\d*)?|\.\d+)(e[+-]?\d+)?$/i;
const TIME =
  /^(\d{4})-(0[1-9]|1[0-2])(?:-(\d\d)(?:[ T](\d\d):(\d\d)(?::(\d\d)(\.\d+)?)?)? ?(Z|UTC|[+-]\d\d(?::?\d\d)?)?)?$/;
/** Numbers and times can be these too, which nothing can draw. */
const ENDLESS = /^([+-]?inf(inity)?|nan)$/i;
const SAMPLE = 1000;

function offset(zone = ""): number {
  const [, sign, hours = "0", minutes = "0"] = /^([+-])(\d\d):?(\d\d)?$/.exec(zone) ?? [];
  return (sign === "-" ? -1 : 1) * (Number(hours) * 60 + Number(minutes)) * 60_000;
}

/** Milliseconds as clocks show them where the text was written. NaN when it is not a time. */
export function timeOf(text: string): number {
  const [found, y, mo, d = 1, h = 0, mi = 0, s = 0, part = 0] = TIME.exec(text) ?? [];
  if (found === undefined) {
    return NaN;
  }
  const day = Date.UTC(Number(y), Number(mo) - 1, Number(d), Number(h), Number(mi), Number(s));
  return day + Number(part) * 1000;
}

/** The moment itself: what `timeOf` says, without the time zone. */
export const instantOf = (text: string): number => timeOf(text) - offset(TIME.exec(text)?.[8]);

function kindOf(texts: string[]): Kind {
  const known = texts.filter((text) => !ENDLESS.test(text));
  if (known.length === 0) {
    return "text";
  }
  return known.every((text) => NUMBER.test(text))
    ? "number"
    : known.every((text) => TIME.test(text))
      ? "time"
      : "text";
}

/** The values decide, not the type: its name depends on the database. */
export function describe(names: string[], rows: readonly (readonly Value[])[]): Column[] {
  const sample = rows.slice(0, SAMPLE);
  return names.map((name, column) => {
    const texts = sample.flatMap((row) => row[column] ?? []);
    return { name, kind: kindOf(texts), distinct: new Set(texts).size };
  });
}

/** Numbers that name a row more than they measure it. */
export const isKey = ({ name }: Column): boolean => /(^|[_ ])(id|key)$|[a-z]I[dD]$/i.test(name);

/** The chart that is most likely to say something. */
export function suggest(columns: Column[]): Setup {
  const all = (kind: Kind, from = 0): number[] =>
    columns.flatMap((column, i) =>
      column.kind === kind && column.distinct > from && !(kind === "number" && isKey(column))
        ? [i]
        : [],
    );
  const [measure, other] = all("number", 1).concat(all("number")).filter(unique);
  const ys = [measure ?? ROWS];
  const [time] = all("time", 1);
  const texts = all("text", 1);
  // Few enough to be compared.
  const group = texts.find((i) => (columns[i]?.distinct ?? 0) <= 30);
  if (time !== undefined && (measure !== undefined || group === undefined)) {
    return { shape: "lines", x: time, ys, largest: false };
  }
  if (group !== undefined) {
    return { shape: "bars", x: group, ys, largest: true };
  }
  if (measure !== undefined && other !== undefined) {
    return { shape: "points", x: measure, ys: [other], largest: false };
  }
  if (texts[0] !== undefined) {
    return { shape: "bars", x: texts[0], ys, largest: true };
  }
  return measure === undefined
    ? { shape: "bars", x: columns.length > 0 ? 0 : ROWS, ys, largest: true }
    : { shape: "lines", x: ROWS, ys, largest: false };
}

const unique = <T>(value: T, index: number, all: T[]): boolean => all.indexOf(value) === index;

/** What `next` can keep of the choices made for another shape. */
export function reshape(setup: Setup, shape: Shape, columns: Column[]): Setup {
  const single = shape === "pie" || shape === "points";
  let { x, ys } = setup;
  if (shape === "points") {
    const numbers = columns.flatMap(({ kind }, i) => (kind === "number" ? [i] : []));
    ys = ys.filter((y) => y !== ROWS);
    if (ys.length === 0) {
      ys = numbers.filter((i) => i !== x).slice(0, 1);
    }
    if (columns[x]?.kind === "text") {
      x = numbers.find((i) => !ys.includes(i)) ?? ROWS;
    }
  }
  const named = (one: Shape): boolean => one === "bars" || one === "pie";
  // Times and numbers have an order of their own.
  const largest = named(setup.shape) ? setup.largest : columns[x]?.kind === "text";
  return { shape, x, ys: single ? ys.slice(0, 1) : ys, largest };
}

/** The order of two amounts that are the same once rounded. */
function closer(a: Group, b: Group): number {
  const [one, other] = [a, b].map(({ values }) => exact(values[0]?.text ?? ""));
  return one && other ? compare(other, one) : 0;
}

interface Sum {
  /** Of the only row, as it was written. */
  text: string;
  total: Exact;
  count: number;
}

export function seriesOf(
  columns: Column[],
  rows: readonly (readonly Value[])[],
  { shape, x, ys, largest }: Setup,
): Series {
  const kind = x === ROWS ? "number" : (columns[x]?.kind ?? "text");
  const alone = x === ROWS || shape === "points";
  const placed = kind !== "text" && shape !== "bars" && shape !== "pie";
  const groups = new Map<string | null | number, { at: number; sums: Sum[]; rows: number }>();
  let empty = 0;
  let zone: number | undefined;
  rows.forEach((row, index) => {
    const value = x === ROWS ? String(index + 1) : row[x];
    const numbers = ys.map((y) => (y === ROWS ? undefined : exact(row[y] ?? "")));
    let at = 0;
    if (placed) {
      at = kind === "time" ? timeOf(value ?? "") : exact(value ?? "") ? Number(value) : NaN;
      if (kind === "time" && Number.isFinite(at)) {
        // The clock of the first row, so that the order is the one of time.
        const here = offset(TIME.exec(value ?? "")?.[8]);
        zone ??= here;
        at += zone - here;
      }
    }
    if (value === undefined || !Number.isFinite(at)) {
      empty++;
      return;
    }
    if (!ys.includes(ROWS) && !numbers.some(Boolean)) {
      empty++;
      if (shape !== "lines" && shape !== "areas") {
        return;
      }
    }
    const key = alone ? index : value;
    let group = groups.get(key);
    if (!group) {
      group = { at, sums: [], rows: 0 };
      groups.set(key, group);
    }
    group.rows++;
    for (const [i, number] of numbers.entries()) {
      if (number) {
        const sum = group.sums[i];
        group.sums[i] = sum
          ? { text: "", total: add(sum.total, number), count: sum.count + 1 }
          : { text: row[ys[i] ?? 0] ?? "", total: number, count: 1 };
      }
    }
  });
  let summed = false;
  const made = [...groups].map(([key, { at, sums, rows: count }]): Group => {
    summed ||= sums.some((sum) => sum.count > 1);
    const name =
      typeof key === "number" ? (x === ROWS ? `Row ${String(key + 1)}` : rows[key]?.[x]) : key;
    const values = ys.map((y, i) => {
      if (y === ROWS) {
        return { text: String(count), size: count };
      }
      const sum = sums[i];
      const text = sum && (sum.count === 1 ? sum.text : write(sum.total));
      return text === undefined ? undefined : { text, size: Number(text) };
    });
    return { label: name === "" ? "(empty text)" : (name ?? "NULL"), at, values, rows: count };
  });
  if (placed) {
    made.sort((a, b) => a.at - b.at);
  } else {
    made.forEach((group, index) => (group.at = index));
    if (largest && (shape === "bars" || shape === "pie")) {
      const size = ({ values }: Group): number => values[0]?.size ?? -Infinity;
      made.sort((a, b) => size(b) - size(a) || closer(a, b) || a.at - b.at);
    }
  }
  const names = ys.map((y) =>
    y === ROWS ? "Rows" : `${summed ? "Sum of " : ""}${columns[y]?.name ?? ""}`,
  );
  return { names, groups: made, empty };
}

/** The `keep` first slices and the rest together, so that they always make the whole. */
export function slices(groups: Group[], keep: number): { slices: Group[]; total: string } {
  const drawn = groups.filter(({ values }) => (values[0]?.size ?? 0) > 0);
  const zero: Exact = { digits: 0n, scale: 0 };
  const sum = (some: Group[]): Amount => {
    const text = write(
      some.reduce((total, { values }) => add(total, exact(values[0]?.text ?? "") ?? zero), zero),
    );
    return { text, size: Number(text) };
  };
  const total = sum(drawn).text;
  if (drawn.length <= keep + 1) {
    return { slices: drawn, total };
  }
  const rest = drawn.slice(keep);
  const others: Group = {
    label: `Other (${String(rest.length)} values)`,
    at: keep,
    values: [sum(rest)],
    rows: rest.reduce((count, { rows }) => count + rows, 0),
  };
  return { slices: [...drawn.slice(0, keep), others], total };
}

const whole = new Intl.NumberFormat("en-US");

/** In words, which rows are drawn. `which` says what they have in common, if anything. */
export function covers(rows: {
  read: number;
  /** Selected, or loaded. */
  of: number;
  selected: boolean;
  /** Nothing is left to load. */
  complete: boolean;
  which: string;
}): string {
  const { read, of, selected, complete, which } = rows;
  const count = whole.format(of);
  const noun =
    `${selected ? "selected" : complete ? "" : "loaded"} ${of === 1 ? "row" : "rows"}`.trim();
  if (read < of) {
    return `Only the first ${whole.format(read)} of ${count} ${noun}${which}`;
  }
  if (of === 1 && (selected || complete)) {
    return `The only ${noun}${which}`;
  }
  if (selected) {
    return `The ${count} ${noun}${which}`;
  }
  return complete
    ? `All ${count} ${noun}${which}`
    : `Only the ${count} ${noun}${which}: there may be more`;
}

/** Round numbers between two others, about `count` of them. */
export function ticks(low: number, high: number, count: number): number[] {
  const rough = (high - low) / Math.max(count, 1);
  if (!(rough > 0) || !Number.isFinite(rough)) {
    return [low];
  }
  const power = 10 ** Math.floor(Math.log10(rough));
  const step = ([1, 2, 5].find((times) => times * power >= rough) ?? 10) * power;
  const found: number[] = [];
  // Divisions fall next to the whole number: 0.3 is not quite 3 × 0.1.
  for (
    let i = Math.ceil(low / step - 1e-9);
    i * step <= high + step * 1e-9 && found.length <= 2 * count + 2;
    i++
  ) {
    // Not a sum: its error would grow. Neither -0.
    found.push(Number((i * step).toPrecision(15)) + 0);
  }
  return found.length > 0 ? found : [low];
}

/** Short words for round numbers, with enough digits to tell them apart. */
export function tickLabels(values: number[]): string[] {
  const most = Math.max(...values.map(Math.abs));
  const step = values.length > 1 ? Math.abs((values[1] ?? 0) - (values[0] ?? 0)) : most;
  const apart = step > 0 ? Math.ceil(Math.log10(most / step)) : 4;
  if (most >= 1e15 || (most > 0 && most < 1e-4)) {
    const digits = Math.min(Math.max(apart, 2), 15);
    return values.map((value) =>
      value === 0 ? "0" : value.toExponential(digits).replace("e+", "e"),
    );
  }
  const digits = Math.min(apart + 2, 15);
  const format = new Intl.NumberFormat("en-US", {
    maximumSignificantDigits: Math.max(digits, 1),
    // 2024 may be a year.
    useGrouping: "min2",
    ...(most >= 1e5 && { notation: "compact" }),
  });
  return values.map((value) => format.format(value));
}

const [MINUTE, HOUR, DAY] = [60_000, 3_600_000, 86_400_000];
const STEPS = [
  ...[1, 5, 15, 30].map((n) => n * 1000),
  ...[1, 5, 15, 30].map((n) => n * MINUTE),
  ...[1, 3, 6, 12].map((n) => n * HOUR),
  ...[1, 2, 7, 14].map((n) => n * DAY),
];

/** The same for times: the starts of minutes, days, months or years. */
export function timeTicks(
  low: number,
  high: number,
  count: number,
): { at: number; label: string }[] {
  const rough = (high - low) / Math.max(count, 1);
  const iso = (at: number): string => new Date(at).toISOString();
  const step = STEPS.find((size) => size >= rough);
  if (rough <= 1000 / 5) {
    return [low, high]
      .filter(unique)
      .map((at) => ({ at, label: iso(at).slice(11, 23).replace(".000", "") }));
  }
  if (step !== undefined) {
    const found = [];
    for (let at = Math.ceil(low / step) * step; at <= high; at += step) {
      const [day, clock] = [iso(at).slice(0, 10), iso(at).slice(11, step < MINUTE ? 19 : 16)];
      found.push({ at, label: step >= DAY || at % DAY === 0 ? day : clock });
    }
    return found;
  }
  const months = rough / (30.4375 * DAY);
  const every = [1, 3, 6].find((n) => n >= months) ?? 12 * yearStep(months / 12);
  const found = [];
  const first = new Date(low).getUTCFullYear();
  for (let month = (first - (first % Math.max(every / 12, 1))) * 12; ; month += every) {
    const at = new Date(0).setUTCFullYear(Math.floor(month / 12), month % 12, 1);
    if (at > high) {
      return found;
    }
    if (at >= low) {
      found.push({ at, label: iso(at).slice(0, every >= 12 ? 4 : 7) });
    }
  }
}

function yearStep(years: number): number {
  const power = 10 ** Math.floor(Math.log10(Math.max(years, 1)));
  return ([1, 2, 5].find((times) => times * power >= years) ?? 10) * power;
}

/**
 * Which points a line needs: in each pixel across, the first, the lowest, the highest and the
 * last. What is drawn is the same, whatever the number of rows.
 */
export function thin(points: { x: number; y: number }[]): { x: number; y: number }[] {
  const found: { x: number; y: number }[] = [];
  for (let start = 0; start < points.length;) {
    const pixel = Math.floor(points[start]?.x ?? 0);
    let end = start;
    let [low, high] = [start, start];
    while (end < points.length && Math.floor(points[end]?.x ?? 0) === pixel) {
      low = (points[end]?.y ?? 0) < (points[low]?.y ?? 0) ? end : low;
      high = (points[end]?.y ?? 0) > (points[high]?.y ?? 0) ? end : high;
      end++;
    }
    const kept = [start, low, high, end - 1].sort((a, b) => a - b).filter(unique);
    found.push(...kept.flatMap((index) => points[index] ?? []));
    start = end;
  }
  return found;
}
