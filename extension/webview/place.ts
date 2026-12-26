// What the map of a value shows, and what it says. No page here: this is tested alone.

import type { Place, Point } from "../src/messages.ts";
import { ticks } from "./chart.ts";

export interface Tick {
  /** Between 0 and the width or the height. */
  at: number;
  label: string;
  /** The equator, the first meridian, or 0. */
  main: boolean;
}

export interface Sheet {
  width: number;
  height: number;
  /** Paths of SVG. Points are lines of no length, which round ends make visible. */
  areas: string;
  lines: string;
  points: string;
  across: Tick[];
  up: Tick[];
  /** Where the world ends, when it is smaller than the sheet. */
  edges: { left: number; right: number; top: number; bottom: number };
  /** A length on the sheet, in words. Undefined when the sheet has no scale, or several. */
  bar: { length: number; label: string } | undefined;
}

export interface Drawing {
  /** Undefined when there is nothing true to draw. */
  sheet: Sheet | undefined;
  /** Where it is. */
  title: string;
  /** What to know about the drawing. */
  notes: string[];
}

interface Window {
  left: number;
  right: number;
  bottom: number;
  top: number;
}

const SMALL = 1e-9;
/** Metres in a degree of latitude, on average. */
const DEGREE = 111_195;

/** Back between -180 and 180: a shape across the 180th meridian goes on after it. */
const wrap = (x: number): number =>
  x > 180 || x < -180 ? ((((x + 180) % 360) + 360) % 360) - 180 : x;

/** As exact as the value, and never with an exponent. */
const plain = (value: number): string =>
  Math.abs(value) < 1e-6 && value !== 0 ? value.toFixed(12).replace(/0+$/, "") : String(value);

const side = (value: number, sides: string): string => {
  const letter = value === 0 ? "" : ` ${sides.charAt(value < 0 ? 1 : 0)}`;
  return `${plain(Math.abs(value))}°${letter}`;
};
export const latitude = (y: number): string => side(y, "NS");
export const longitude = (x: number): string => side(Number(wrap(x).toPrecision(15)), "EW");

/** The lines go the short way round, as on a globe. Undefined when one goes round a pole. */
function unrolled(shapes: Place["shapes"]): Place["shapes"] | undefined {
  let start: number | undefined;
  const near = (x: number, to: number): number => x + 360 * Math.round((to - x) / 360);
  const found = shapes.map(({ kind, lines }) => ({
    kind,
    lines: lines.map((line) => {
      let last = start;
      const moved = line.map(([x, y]): Point => {
        last = last === undefined ? x : near(x, last);
        start ??= last;
        return [last, y];
      });
      return moved;
    }),
  }));
  const closes = (line: Point[]): boolean =>
    Math.abs((line[0]?.[0] ?? 0) - (line.at(-1)?.[0] ?? 0)) < 180;
  return found.every(({ kind, lines }) => kind !== "polygon" || lines.every(closes))
    ? found
    : undefined;
}

function boundsOf(points: Iterable<Point>): Window {
  const found = { left: Infinity, right: -Infinity, bottom: Infinity, top: -Infinity };
  for (const [x, y] of points) {
    found.left = Math.min(found.left, x);
    found.right = Math.max(found.right, x);
    found.bottom = Math.min(found.bottom, y);
    found.top = Math.max(found.top, y);
  }
  return found;
}

const count = (number: number, noun: string): string =>
  `${number.toLocaleString("en-US")} ${noun}${number === 1 ? "" : "s"}`;

/** `to` between two values that differ. */
const range = (low: number, high: number, write: (value: number) => string): string =>
  low === high ? write(low) : `${write(low)} to ${write(high)}`;

function barOf(scale: number, width: number): Sheet["bar"] {
  const most = (width / 3 / scale) * DEGREE;
  const power = 10 ** Math.floor(Math.log10(most));
  const metres = ([5, 2].find((times) => times * power <= most) ?? 1) * power;
  // Less than a millimetre means nothing on the ground.
  if (metres < 0.001) {
    return undefined;
  }
  const [size, unit] =
    metres >= 1000 ? [metres / 1000, "km"] : metres >= 1 ? [metres, "m"] : [metres * 1000, "mm"];
  const label = `${Number(size.toPrecision(3)).toLocaleString("en-US")} ${unit}`;
  return { length: (metres / DEGREE) * scale, label };
}

/** What to draw on `width` pixels. */
export function drawingOf(place: Place, width: number): Drawing {
  const notes: string[] = [];
  let { shapes } = place;
  const all = (): Point[] => shapes.flatMap(({ lines }) => lines.flat());
  const points = all();
  if (points.length === 0) {
    return { sheet: undefined, title: "Empty: there is nothing to draw.", notes };
  }
  const inRange = points.every(([x, y]) => Math.abs(x) <= 360 && Math.abs(y) <= 90);
  const degrees = place.degrees && inRange;
  if (place.degrees && !inRange) {
    notes.push(
      `Its system is in degrees (${place.system ?? "geography"}), but these numbers are no longitudes and latitudes: they are drawn as x and y.`,
    );
  } else if (!degrees) {
    notes.push(
      place.system === null
        ? "This value does not say its system of coordinates: x and y are drawn as they are, not as a longitude and a latitude."
        : `Its system (${place.system}) is not one that Rowdeo knows to be in degrees: x and y are drawn as they are, not as a longitude and a latitude.`,
    );
  }
  if (degrees && place.round) {
    const flat = unrolled(shapes);
    if (!flat) {
      const title = "This shape goes round a pole: a flat grid cannot show it.";
      return { sheet: undefined, title, notes: [] };
    }
    shapes = flat;
  } else if (
    degrees &&
    shapes.some(({ lines }) =>
      lines.some((line) => line.some(([x], i) => Math.abs(x - (line[i - 1]?.[0] ?? x)) > 180)),
    )
  ) {
    notes.push("A line crosses more than half of the world: it may be meant to go the other way.");
  }
  const box = boundsOf(all());
  const [x, y] = degrees ? [longitude, latitude] : [plain, plain];
  const one = box.left === box.right && box.bottom === box.top;
  const kinds = new Set(shapes.map(({ kind }) => kind));
  const [kind] = kinds;
  const what =
    kinds.size > 1 ? count(shapes.length, "shape") : count(shapes.length, kind ?? "shape");
  const where = degrees
    ? `${range(box.bottom, box.top, y)}, ${range(box.left, box.right, x)}`
    : `x ${range(box.left, box.right, x)}, y ${range(box.bottom, box.top, y)}`;
  const alone = shapes.length === 1 && kind === "point";
  const title = alone
    ? where
    : `${what}${kinds.size === 1 && kind === "point" ? "" : `, ${count(points.length, "point")}`}: ${where}`;
  const wide = Math.max(box.right - box.left, box.top - box.bottom);
  if (degrees && place.round && kind !== "point" && wide > 5) {
    notes.push("Lines are drawn straight here, but on a globe they follow its curve.");
  }
  if (place.more) {
    notes.push("Its heights or measures are not drawn.");
  }

  // A point alone has no size: where it is in the world says more than an empty sheet.
  const world = degrees && one;
  const least = Math.max(1, Math.abs(box.left) * 1e-6, Math.abs(box.bottom) * 1e-6);
  const view: Window = world
    ? { left: -180, right: 180, bottom: -90, top: 90 }
    : one
      ? {
          left: box.left - least,
          right: box.right + least,
          bottom: box.bottom - least,
          top: box.top + least,
        }
      : box;
  // At this latitude, a degree of longitude is shorter than one of latitude.
  const middle = (view.bottom + view.top) / 2;
  const narrow = degrees && !world ? Math.max(Math.cos((middle * Math.PI) / 180), 0.05) : 1;
  const margin = world ? 0 : 14;
  const [spanX, spanY] = [(view.right - view.left) * narrow, view.top - view.bottom];
  const inner = width - 2 * margin;
  const height = world
    ? width / 2
    : Math.min(Math.max((spanY / Math.max(spanX, spanY * SMALL)) * inner, 90), one ? 90 : 180) +
      2 * margin;
  const scale = Math.min(
    spanX > 0 ? inner / spanX : Infinity,
    spanY > 0 ? (height - 2 * margin) / spanY : Infinity,
  );
  const center = (view.left + view.right) / 2;
  const toX = (value: number): number => width / 2 + (value - center) * narrow * scale;
  const toY = (value: number): number => height / 2 - (value - middle) * scale;
  const seen: Window = {
    left: center - width / 2 / scale / narrow,
    right: center + width / 2 / scale / narrow,
    bottom: middle - height / 2 / scale,
    top: middle + height / 2 / scale,
  };
  if (degrees) {
    seen.bottom = Math.max(seen.bottom, -90);
    seen.top = Math.min(seen.top, 90);
    seen.left = Math.max(seen.left, center - 180);
    seen.right = Math.min(seen.right, center + 180);
  }
  const marks = (
    low: number,
    high: number,
    most: number,
    to: (value: number) => number,
    label: (value: number) => string,
  ): Tick[] =>
    ticks(low, high, most)
      .filter((value) => value >= low && value <= high)
      .map((value) => ({ at: to(value), label: label(value), main: value === 0 }));
  const steps = (values: number): number => Math.max(Math.floor(values), 2);
  const across = world
    ? [-120, -60, 0, 60, 120].map((v) => ({ at: toX(v), label: x(v), main: v === 0 }))
    : marks(seen.left, seen.right, steps(width / 60), toX, x);
  const up = world
    ? [-60, -30, 0, 30, 60].map((v) => ({ at: toY(v), label: y(v), main: v === 0 }))
    : marks(seen.bottom, seen.top, steps(height / 45), toY, y);

  // To a tenth of a pixel, and nothing for the points that fall on the last one.
  const path = (line: Point[]): string => {
    let last = "";
    const steps: string[] = [];
    for (const [px, py] of line) {
      const next = `${toX(px).toFixed(1)} ${toY(py).toFixed(1)}`;
      if (next !== last) {
        steps.push(next);
        last = next;
      }
    }
    // A line smaller than that is still there.
    return `M${steps.join("L")}${steps.length === 1 ? "h0" : ""}`;
  };
  const paths = (of: string): string => {
    const lines = shapes.filter(({ kind }) => kind === of).flatMap((shape) => shape.lines);
    return [...new Set(lines.filter((line) => line.length > 0).map(path))].join("");
  };
  return {
    sheet: {
      width,
      height,
      areas: paths("polygon"),
      lines: paths("line"),
      points: paths("point"),
      across,
      up,
      edges: {
        left: Math.max(toX(seen.left), 0),
        right: Math.min(toX(seen.right), width),
        top: Math.max(toY(seen.top), 0),
        bottom: Math.min(toY(seen.bottom), height),
      },
      // Further north, the same length would be another one.
      bar: degrees && !world && seen.top - seen.bottom < 10 ? barOf(scale, width) : undefined,
    },
    title,
    notes,
  };
}
