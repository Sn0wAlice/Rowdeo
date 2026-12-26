import {
  MAX_SERIES,
  reshape,
  ROWS,
  seriesOf,
  slices,
  suggest,
  thin,
  tickLabels,
  ticks,
  timeTicks,
  type Column,
  type Group,
  type Series,
  type Setup,
  type Shape,
} from "./chart.ts";
import type { Value } from "./edits.ts";
import type { Look } from "./picture.ts";
import { share } from "./stats.ts";
import { calendarOf, type Calendar } from "./calendar.ts";
import { icon } from "./ui.ts";
import { take, type Grid, type Taken } from "./taken.ts";
import { number, plural } from "./viewer.ts";

// ponytail: draws them all in a page that scrolls; more would need the windowing of the grid.
const MAX_BARS = 200;
const MAX_SLICES = 7;
/** Of a character of the labels. */
const CHAR = 6.6;
const NAME_CHARS = 26;

const SHAPES: Record<Shape, string> = {
  bars: "Bars",
  lines: "Lines",
  areas: "Areas",
  pie: "Pie",
  points: "Points",
};

/** A chart, and how to read it with the pointer or the keyboard. */
interface Drawing {
  svg: SVGElement;
  /** How many places can be read. */
  count: number;
  nearest(x: number, y: number): number;
  /** Where the words go, and what shows the place. */
  at(index: number): { x: number; y: number; cursor: SVGElement[]; words: Words };
}

interface Words {
  title: string;
  lines: { mark?: string; name: string; text: string }[];
}

type Attributes = Record<string, string | number>;

/** Database content only ever goes through `textContent`: it cannot become markup. */
function shape(tag: string, attributes: Attributes, text = ""): SVGElement {
  const made = document.createElementNS("http://www.w3.org/2000/svg", tag);
  for (const [name, value] of Object.entries(attributes)) {
    made.setAttribute(
      name,
      typeof value === "number" ? String(Math.round(value * 100) / 100) : value,
    );
  }
  made.textContent = text;
  return made;
}

function element(tag: string, className = "", text = ""): HTMLElement {
  const made = document.createElement(tag);
  made.className = className;
  made.textContent = text;
  return made;
}

const canvasOf = (width: number, height: number, parts: SVGElement[]): SVGElement => {
  const svg = shape("svg", { width, height, "aria-hidden": "true" });
  svg.append(...parts);
  return svg;
};
const cut = (text: string, chars: number): string => {
  const line = text.replaceAll(/\s+/g, " ");
  return line.length > chars ? `${line.slice(0, chars - 1)}…` : line;
};
const markOf = (index: number): string => `s${String(index % MAX_SERIES)}`;

const wordsOf = ({ label, values, rows }: Group, names: string[]): Words => ({
  title: label,
  lines: [
    ...names.map((name, i) => ({
      ...(names.length > 1 && { mark: markOf(i) }),
      name,
      text: values[i]?.text ?? "No number",
    })),
    ...(rows > 1 && !names.includes("Rows") ? [{ name: "Rows", text: number.format(rows) }] : []),
  ],
});

/** The bounds of an axis, widened to round numbers. */
function axis(
  sizes: number[],
  room: number,
  zero: boolean,
): { low: number; high: number; at: number[] } {
  let [low, high] = [zero ? 0 : Infinity, zero ? 0 : -Infinity];
  for (const size of sizes) {
    low = Math.min(low, size);
    high = Math.max(high, size);
  }
  if (!(high > low)) {
    const around = Math.abs(low) || 1;
    [low, high] = [zero ? Math.min(low, 0) : low - around / 2, high + around / 2];
  }
  const inside = ticks(low, high, room);
  const step = (inside[1] ?? high) - (inside[0] ?? low) || high - low;
  low = Math.floor(low / step + 1e-9) * step;
  high = Math.ceil(high / step - 1e-9) * step;
  return { low, high, at: ticks(low, high, room) };
}

const sizesOf = (groups: Group[]): number[] =>
  groups.flatMap(({ values }) => values.flatMap((value) => value?.size ?? []));

function drawBars({ groups, names }: Series, width: number): Drawing {
  const thickness = names.length > 1 ? 10 : 14;
  const band = names.length * (thickness + 2) + 8;
  const left =
    Math.min(Math.max(...groups.map(({ label }) => label.length), 3), NAME_CHARS) * CHAR + 18;
  const [top, right] = [22, 24];
  const room = Math.max(width - left - right, 40);
  const { low, high, at } = axis(sizesOf(groups), Math.max(Math.floor(room / 90), 1), true);
  const across = (size: number): number => left + ((size - low) / (high - low)) * room;
  const height = top + groups.length * band + 6;
  const labels = tickLabels(at);
  const parts = at.flatMap((size, i) => [
    shape("line", {
      class: size === 0 ? "gridline zero" : "gridline",
      ...{ x1: across(size), x2: across(size), y1: top - 4, y2: height },
    }),
    shape("text", { x: across(size), y: 11, "text-anchor": "middle" }, labels[i]),
  ]);
  groups.forEach(({ label, values }, row) => {
    const y = top + row * band + 4;
    const middle = y + (band - 8) / 2 + 3;
    const name = { class: "name", x: left - 10, y: middle, "text-anchor": "end" };
    parts.push(shape("text", name, cut(label, NAME_CHARS)));
    values.forEach((value, i) => {
      if (value) {
        const [from, to] = [across(0), across(value.size)];
        // One row must still be seen next to a million.
        const long = Math.max(Math.abs(to - from), value.size === 0 ? 0 : 2);
        const place = { x: Math.min(from, to), y: y + i * (thickness + 2), width: long };
        parts.push(
          shape("rect", { class: `fill ${markOf(i)}`, ...place, height: thickness, rx: 2 }),
        );
      }
    });
  });
  return {
    svg: canvasOf(width, height, parts),
    count: groups.length,
    nearest: (_, y) => Math.max(0, Math.min(Math.floor((y - top) / band), groups.length - 1)),
    at(index) {
      const group = groups[index];
      const y = top + index * band;
      return {
        ...{ x: across(Math.max(group?.values[0]?.size ?? 0, 0)), y: y + band / 2 },
        cursor: [shape("rect", { x: 0, y, width, height: band })],
        words: wordsOf(group ?? { label: "", at: 0, values: [], rows: 0 }, names),
      };
    },
  };
}

/** What lines, areas and points have in common: both axes, and where a group goes. */
function frame(
  { groups }: Series,
  kind: Column["kind"],
  box: { width: number; height: number },
  zero: boolean,
) {
  const { width, height } = box;
  const [top, right, bottom] = [10, 18, 26];
  const tall = Math.max(height - top - bottom, 60);
  const up = axis(sizesOf(groups), Math.max(Math.floor(tall / 45), 2), zero);
  const labels = tickLabels(up.at);
  const left = Math.max(...labels.map((label) => label.length)) * CHAR + 12;
  const wide = Math.max(width - left - right, 40);
  const [first, last] = [groups[0]?.at ?? 0, groups.at(-1)?.at ?? 0];
  const x = (at: number): number =>
    last > first ? left + ((at - first) / (last - first)) * wide : left + wide / 2;
  const y = (size: number): number => top + (1 - (size - up.low) / (up.high - up.low)) * tall;
  const parts = up.at.flatMap((size, i) => [
    shape("line", {
      class: size === 0 ? "gridline zero" : "gridline",
      ...{ x1: left, x2: left + wide, y1: y(size), y2: y(size) },
    }),
    shape("text", { x: left - 8, y: y(size) + 4, "text-anchor": "end" }, labels[i]),
  ]);
  const room = Math.max(Math.floor(wide / 95), 1);
  let across: { at: number; label: string }[];
  if (kind === "time") {
    across = timeTicks(first, last, room);
  } else if (kind === "number") {
    const at = ticks(first, last, room);
    const names = tickLabels(at);
    across = at.map((size, i) => ({ at: size, label: names[i] ?? "" }));
  } else {
    const every = Math.ceil(groups.length / room);
    across = groups
      .filter((_, i) => i % every === 0)
      .map(({ at, label }) => ({ at, label: cut(label, 14) }));
  }
  for (const { at, label } of across) {
    // Those at the ends stay inside.
    const half = (label.length * CHAR) / 2;
    const middle = Math.max(half, Math.min(x(at), width - half));
    parts.push(
      shape("line", {
        class: "gridline",
        x1: x(at),
        x2: x(at),
        y1: top + tall,
        y2: top + tall + 4,
      }),
      shape("text", { x: middle, y: top + tall + 18, "text-anchor": "middle" }, label),
    );
  }
  return { x, y, parts, top, tall };
}

const path = (points: { x: number; y: number }[]): string =>
  points.map(({ x, y }, i) => `${i === 0 ? "M" : "L"}${x.toFixed(1)} ${y.toFixed(1)}`).join("");
/** A dot is a line that goes nowhere, with a round end. */
const dots = (points: { x: number; y: number }[]): string =>
  points.map(({ x, y }) => `M${x.toFixed(1)} ${y.toFixed(1)}h0`).join("");

function drawLines(
  series: Series,
  kind: Column["kind"],
  box: { width: number; height: number },
  filled: boolean,
): Drawing {
  const { groups, names } = series;
  const { x, y, parts, top, tall } = frame(series, kind, box, filled);
  names.forEach((_, i) => {
    // A line stops where there is no number.
    const runs: { x: number; y: number }[][] = [[]];
    for (const { at, values } of groups) {
      const size = values[i]?.size;
      if (size === undefined) {
        runs.push([]);
      } else {
        runs.at(-1)?.push({ x: x(at), y: y(size) });
      }
    }
    const drawn = runs.filter((run) => run.length > 0);
    const lines = drawn.map(thin);
    if (filled) {
      const areas = lines.map((run) => {
        const [first, last] = [run[0]?.x ?? 0, run.at(-1)?.x ?? 0];
        const base = y(0);
        return `${path([{ x: first, y: base }, ...run, { x: last, y: base }])}Z`;
      });
      parts.push(shape("path", { class: `shade ${markOf(i)}`, d: areas.join("") }));
    }
    parts.push(shape("path", { class: `line ${markOf(i)}`, d: lines.map(path).join("") }));
    // One alone would not be seen.
    const alone =
      groups.length <= 40 ? drawn.flat() : drawn.filter(({ length }) => length === 1).flat();
    parts.push(shape("path", { class: `dots ${markOf(i)}`, d: dots(alone) }));
  });
  return {
    svg: canvasOf(box.width, box.height, parts),
    count: groups.length,
    nearest(pointer) {
      let [low, high] = [0, groups.length - 1];
      while (high - low > 1) {
        const middle = (low + high) >> 1;
        [low, high] = x(groups[middle]?.at ?? 0) <= pointer ? [middle, high] : [low, middle];
      }
      const far = (index: number): number => Math.abs(x(groups[index]?.at ?? 0) - pointer);
      return far(high) < far(low) ? high : low;
    },
    at(index) {
      const group = groups[index] ?? { label: "", at: 0, values: [], rows: 0 };
      const at = x(group.at);
      const heights = group.values.flatMap((value) => (value ? [y(value.size)] : []));
      return {
        ...{ x: at, y: Math.min(...heights, top + tall / 2) },
        cursor: [
          shape("line", { x1: at, x2: at, y1: top, y2: top + tall }),
          ...heights.map((cy) => shape("circle", { cx: at, cy, r: 5 })),
        ],
        words: wordsOf(group, names),
      };
    },
  };
}

function drawPoints(
  series: Series,
  kind: Column["kind"],
  box: { width: number; height: number },
  across: string,
): Drawing {
  const { x, y, parts } = frame(series, kind, box, false);
  // Those that would cover each other are drawn once, and counted.
  const places = new Map<string, { x: number; y: number; group: Group; count: number }>();
  for (const group of series.groups) {
    const [px, py] = [x(group.at), y(group.values[0]?.size ?? 0)];
    const key = `${String(Math.round(px / 3))} ${String(Math.round(py / 3))}`;
    const place = places.get(key);
    if (place) {
      place.count++;
    } else {
      places.set(key, { x: px, y: py, group, count: 1 });
    }
  }
  const all = [...places.values()];
  parts.push(shape("path", { class: "dots cloud s0", d: dots(all) }));
  return {
    svg: canvasOf(box.width, box.height, parts),
    count: all.length,
    nearest(px, py) {
      const far = (place: { x: number; y: number }): number =>
        (place.x - px) ** 2 + (place.y - py) ** 2;
      return all.reduce((best, place, i) => (far(place) < far(all[best] ?? place) ? i : best), 0);
    },
    at(index) {
      const {
        x: cx,
        y: cy,
        group,
        count,
      } = all[index] ?? { x: 0, y: 0, count: 0, group: undefined };
      return {
        ...{ x: cx, y: cy },
        cursor: [shape("circle", { cx, cy, r: 6 })],
        words: {
          title: count > 1 ? `${plural(count, "row")} here. The first one:` : "",
          lines: [
            { name: across, text: group?.label ?? "" },
            { name: series.names[0] ?? "", text: group?.values[0]?.text ?? "" },
          ],
        },
      };
    },
  };
}

/** The class of a slice: the four colours, the same ones lighter, then grey. */
const sliceMark = (index: number): string =>
  index >= MAX_SLICES ? "others" : `${markOf(index)}${index >= MAX_SERIES ? " soft" : ""}`;

function drawPie(
  series: Series,
  parts: Group[],
  total: string,
  box: { width: number; height: number },
  hollow: boolean,
): Drawing {
  const radius = Math.max(Math.min(box.width, box.height) / 2 - 8, 30);
  const [cx, cy] = [box.width / 2, radius + 6];
  const sizes = parts.map(({ values }) => values[0]?.size ?? 0);
  const sum = sizes.reduce((a, b) => a + b, 0);
  const ends = sizes.map((_, i) => sizes.slice(0, i + 1).reduce((a, b) => a + b, 0) / sum);
  const point = (part: number, r = radius): { x: number; y: number } => ({
    x: cx + r * Math.sin(2 * Math.PI * part),
    y: cy - r * Math.cos(2 * Math.PI * part),
  });
  const hole = hollow ? radius * 0.62 : 0;
  const circle = (r: number): string =>
    `M${String(cx)} ${String(cy - r)}a${String(r)} ${String(r)} 0 1 1 -0.01 0Z`;
  const outline = (index: number): string => {
    const [from, to] = [ends[index - 1] ?? 0, ends[index] ?? 1];
    if (to - from > 0.9999) {
      return circle(radius) + (hollow ? circle(hole) : "");
    }
    const large = to - from > 0.5 ? "1" : "0";
    const [a, b] = [point(from), point(to)];
    const [c, d] = [point(to, hole), point(from, hole)];
    const r = radius.toFixed(1);
    const inner = hollow
      ? `A${hole.toFixed(1)} ${hole.toFixed(1)} 0 ${large} 0 ${d.x.toFixed(1)} ${d.y.toFixed(1)}`
      : "";
    return `M${d.x.toFixed(1)} ${d.y.toFixed(1)}L${a.x.toFixed(1)} ${a.y.toFixed(1)}A${r} ${r} 0 ${large} 1 ${b.x.toFixed(1)} ${b.y.toFixed(1)}L${c.x.toFixed(1)} ${c.y.toFixed(1)}${inner}Z`;
  };
  const marks = parts.map((_, i) =>
    shape("path", { class: `fill slice ${sliceMark(i)}`, d: outline(i), "fill-rule": "evenodd" }),
  );
  if (hollow) {
    const middle = { class: "name", x: cx, y: cy + 4, "text-anchor": "middle" };
    marks.push(shape("text", middle, cut(total, Math.floor((2 * hole) / CHAR) - 2)));
  }
  return {
    svg: canvasOf(box.width, 2 * radius + 12, marks),
    count: parts.length,
    nearest(x, y) {
      const part = (Math.atan2(x - cx, cy - y) / (2 * Math.PI) + 1) % 1;
      const found = ends.findIndex((end) => part <= end);
      return found < 0 ? ends.length - 1 : found;
    },
    at(index) {
      const [from, to] = [ends[index - 1] ?? 0, ends[index] ?? 1];
      const group = parts[index] ?? { label: "", at: 0, values: [], rows: 0 };
      const words = wordsOf(group, series.names);
      words.lines.push(
        { name: "Share", text: share(sizes[index] ?? 0, sum) },
        { name: "Total", text: total },
      );
      return {
        ...point((from + to) / 2, radius * (hollow ? 0.81 : 0.7)),
        cursor: [shape("path", { d: outline(index) })],
        words,
      };
    },
  };
}

/** A square for each day, in columns of a week. */
function drawCalendar(
  { groups, names }: Series,
  { days, strips, weeks }: Calendar,
  width: number,
): Drawing {
  const [left, top] = [34, 18];
  const step = Math.max(8, Math.min(Math.floor((width - left) / weeks), 17));
  const strip = top + 7 * step + 10;
  const place = ({ at, week, weekday }: Calendar["days"][number]): { x: number; y: number } => ({
    x: left + week * step,
    y: at * strip + top + weekday * step,
  });
  const size = { width: step - 3, height: step - 3, rx: 2 };
  const parts = Array.from({ length: strips }, (_, at) =>
    ["Mon", "", "Wed", "", "Fri"].map((name, weekday) =>
      shape("text", { x: 0, y: at * strip + top + weekday * step + step - 4 }, name),
    ),
  ).flat();
  for (const day of days) {
    if (day.month !== "") {
      parts.push(shape("text", { x: place(day).x, y: day.at * strip + 11 }, day.month));
    }
    parts.push(shape("rect", { class: `fill day l${String(day.level)}`, ...place(day), ...size }));
  }
  return {
    svg: canvasOf(left + weeks * step, strips * strip, parts),
    count: days.length,
    nearest(x, y) {
      const far = (day: Calendar["days"][number]): number => {
        const { x: dx, y: dy } = place(day);
        return (dx + step / 2 - x) ** 2 + (dy + step / 2 - y) ** 2;
      };
      return days.reduce((best, day, i) => (far(day) < far(days[best] ?? day) ? i : best), 0);
    },
    at(index) {
      const day = days[index];
      const { x, y } = day ? place(day) : { x: 0, y: 0 };
      const group = groups[day?.group ?? -1];
      const title = day?.name ?? "";
      return {
        ...{ x: x + step / 2, y: y + step / 2 },
        cursor: [
          shape("rect", {
            class: "here",
            x: x - 1,
            y: y - 1,
            width: step - 1,
            height: step - 1,
            rx: 3,
          }),
        ],
        words: group
          ? { ...wordsOf(group, names), title }
          : { title, lines: [{ name: "Rows", text: "0" }] },
      };
    },
  };
}

const LOOKS: Record<Look, string> = { ...SHAPES, donut: "Donut", calendar: "Calendar" };

export interface Chart {
  /** For a calendar, `first` draws lines across days. */
  draw(taken: Taken, first: Setup, as?: Look): void;
  /** Forgets the rows. */
  clear(): void;
}

/** Adds a chart to `host`: which rows it draws, its legend and the drawing, to read one by one. */
export function createChart(host: HTMLElement): Chart {
  const drawn = element("p", "drawn");
  const legend = element("ul", "legend");
  const canvas = element("div", "canvas");
  const sheet = element("div", "sheet");
  const tip = element("div", "tip");
  canvas.tabIndex = 0;
  canvas.role = "application";
  tip.role = "status";
  canvas.append(sheet);
  host.append(drawn, legend, canvas);

  let columns: Column[] = [];
  let rows: (readonly Value[])[] = [];
  let setup: Setup = { shape: "bars", x: ROWS, ys: [ROWS], largest: true };
  let look: Look = "bars";
  let covered = "";
  let drawing: Drawing | undefined;
  let cursor: SVGElement | undefined;
  let place = -1;

  function draw(): void {
    drawing = undefined;
    cursor = undefined;
    place = -1;
    tip.replaceChildren();
    legend.replaceChildren();
    const series = seriesOf(columns, rows, setup);
    const { groups, names, empty } = series;
    const { shape: now } = setup;
    const notes: string[] = [];
    if (empty > 0) {
      notes.push(`${plural(empty, "row")} with nothing to draw`);
    }
    const kind = setup.x === ROWS ? "number" : (columns[setup.x]?.kind ?? "text");
    let none = names.length === 0 ? "Choose a value to draw." : "There is no number to draw here.";
    const bars = groups.slice(0, MAX_BARS);
    const pie = slices(groups, MAX_SLICES);
    let some = names.length > 0 && sizesOf(groups).length > 0;
    if (now === "pie" || look === "calendar") {
      if (sizesOf(groups).some((size) => size < 0)) {
        none = `A ${look} cannot show negative numbers. Try bars.`;
        some = false;
      }
      some &&= now !== "pie" || pie.slices.length > 0;
    }
    // The words come first: the drawing takes the room they leave.
    if (now === "bars" && bars.length < groups.length) {
      const which = setup.largest
        ? `The ${String(MAX_BARS)} largest`
        : `The first ${String(MAX_BARS)}`;
      notes.push(`${which} of ${number.format(groups.length)} bars`);
    }
    const calendar = some && look === "calendar" ? calendarOf(groups) : undefined;
    if (calendar?.since) {
      notes.push(`Only since ${calendar.since}`);
    }
    drawn.replaceChildren(element("b", "", covered), notes.map((note) => ` · ${note}`).join(""));
    if (some && now === "pie") {
      const sum = sizesOf(pie.slices).reduce((a, b) => a + b, 0);
      showLegend(
        pie.slices.map(({ label, values }, i) => ({
          mark: sliceMark(i),
          text: `${cut(label, 40)}: ${values[0]?.text ?? ""} (${share(values[0]?.size ?? 0, sum)})`,
        })),
      );
    } else if (calendar) {
      const steps = ["Less", "", "", "", "More"];
      showLegend(steps.map((text, level) => ({ mark: `day l${String(level)}`, text })));
    } else if (some && names.length > 1) {
      showLegend(names.map((text, i) => ({ mark: markOf(i), text })));
    }
    sheet.replaceChildren();
    const box = { width: canvas.clientWidth, height: canvas.clientHeight };
    if (calendar) {
      drawing = drawCalendar(series, calendar, box.width);
    } else if (some) {
      switch (now) {
        case "bars":
          // Without the scrollbar that a long chart brings.
          drawing = drawBars({ ...series, groups: bars }, box.width - 12);
          break;
        case "pie":
          drawing = drawPie(series, pie.slices, pie.total, box, look === "donut");
          break;
        case "points":
          drawing = drawPoints(
            series,
            kind,
            box,
            setup.x === ROWS ? "Row" : (columns[setup.x]?.name ?? ""),
          );
          break;
        default:
          drawing = drawLines(series, kind, box, now === "areas");
      }
    }
    const by = setup.x === ROWS ? "row number" : (columns[setup.x]?.name ?? "");
    canvas.ariaLabel = drawing
      ? `${LOOKS[look]}: ${names.join(", ")} by ${by}. The arrow keys read the values.`
      : none;
    sheet.replaceChildren(drawing?.svg ?? element("p", "none", none), tip);
  }

  function showLegend(entries: { mark: string; text: string }[]): void {
    legend.replaceChildren(
      ...entries.map(({ mark, text }) => {
        const item = element("li");
        item.append(swatch(mark), text);
        return item;
      }),
    );
  }

  function swatch(mark: string): SVGElement {
    const lines = look === "lines" || look === "areas";
    const svg = shape("svg", { class: "swatch", viewBox: "0 0 20 10", "aria-hidden": "true" });
    svg.append(
      lines
        ? shape("path", { class: `line ${mark}`, d: "M1 5H19" })
        : shape("rect", { class: `fill ${mark}`, x: 5, width: 10, height: 10, rx: 2 }),
    );
    return svg;
  }

  function point(index: number, scroll = false): void {
    if (!drawing || index === place) {
      return;
    }
    place = index;
    cursor?.remove();
    cursor = undefined;
    tip.replaceChildren();
    if (index < 0) {
      return;
    }
    const { x: left, y: top, cursor: marks, words } = drawing.at(index);
    cursor = shape("g", { class: "cursor" });
    cursor.append(...marks);
    drawing.svg.append(cursor);
    if (words.title !== "") {
      tip.append(element("div", "", cut(words.title, 300)));
    }
    tip.append(
      ...words.lines.map(({ mark, name, text }) => {
        const line = element("div");
        line.append(
          ...(mark ? [swatch(mark)] : []),
          element("i", "", `${name}: `),
          element("b", "", cut(text, 300)),
        );
        return line;
      }),
    );
    // Next to the place, on the side with room.
    const [wide, tall] = [tip.offsetWidth, tip.offsetHeight];
    const beside = left + 14 + wide > sheet.clientWidth ? left - 14 - wide : left + 14;
    const above = Math.min(top - tall / 2, sheet.clientHeight - tall);
    tip.style.transform = `translate(${String(Math.max(beside, 0))}px, ${String(Math.max(above, 0))}px)`;
    if (scroll) {
      canvas.scrollTop = Math.max(
        Math.min(canvas.scrollTop, top - 60),
        top + 60 - canvas.clientHeight,
      );
    }
  }

  sheet.addEventListener("pointermove", (event) => {
    const { left, top } = sheet.getBoundingClientRect();
    if (drawing) {
      point(drawing.nearest(event.clientX - left, event.clientY - top));
    }
  });
  sheet.addEventListener("pointerleave", () => {
    point(-1);
  });
  canvas.addEventListener("keydown", (event) => {
    const last = (drawing?.count ?? 0) - 1;
    const page = Math.max(Math.round(last / 10), 1);
    const to = {
      ArrowLeft: place - 1,
      ArrowUp: place - 1,
      ArrowRight: place + 1,
      ArrowDown: place + 1,
      PageUp: place - page,
      PageDown: place + page,
      Home: 0,
      End: last,
    }[event.key];
    if (to !== undefined && last >= 0) {
      event.preventDefault();
      point(Math.max(0, Math.min(to, last)), true);
    }
  });
  new ResizeObserver(() => {
    if (rows.length > 0 && canvas.clientWidth > 0) {
      const kept = place;
      draw();
      point(Math.min(kept, (drawing?.count ?? 0) - 1));
    }
  }).observe(canvas);
  return {
    draw(taken, first, as = first.shape) {
      ({ columns, rows, covered } = taken);
      setup = first;
      look = as;
      draw();
    },
    clear() {
      // A million values are not kept for nothing.
      rows = [];
      drawing = undefined;
      sheet.replaceChildren();
    },
  };
}

/** A dialog with a chart of the selected cells, or of every loaded row. Returns how to draw others. */
export function createPlot(
  grid: Grid,
  button: HTMLButtonElement,
): (taken: Taken, first: Setup) => void {
  const dialog = document.createElement("dialog");
  dialog.className = "plotter";
  dialog.setAttribute("aria-labelledby", "plot-title");
  dialog.innerHTML = `
  <header>
    <h2 id="plot-title">Chart</h2>
    <button class="close quiet square" aria-label="Close" title="Close (Escape)">${icon("close")}</button>
  </header>
  <div class="setup">
    <span class="shapes" role="group" aria-label="Chart">
      ${Object.entries(SHAPES)
        .map(([name, label]) => `<button class="quiet" data-shape="${name}">${label}</button>`)
        .join("")}
    </span>
    <label><span class="across"></span> <span class="select"><select class="x"></select>${icon("chevron")}</span></label>
    <label class="ordered">Order <span class="select"><select class="order"><option value="largest">Largest first</option><option value="rows">As in the rows</option></select>${icon("chevron")}</span></label>
  </div>
  <fieldset class="ys"></fieldset>`;
  document.body.append(dialog);
  const part = <T extends HTMLElement>(selector: string): T => {
    const found = dialog.querySelector<T>(selector);
    if (!found) {
      throw new Error(`no ${selector}`);
    }
    return found;
  };
  const x = part<HTMLSelectElement>(".x");
  const order = part<HTMLSelectElement>(".order");
  const values = part(".ys");
  const chart = createChart(dialog);

  let taken: Taken = { columns: [], rows: [], covered: "" };
  let setup: Setup = { shape: "bars", x: ROWS, ys: [ROWS], largest: true };

  function choose(): void {
    const { columns, grouped = false } = taken;
    const { shape: now } = setup;
    dialog.querySelectorAll<HTMLButtonElement>("[data-shape]").forEach((choice) => {
      choice.ariaPressed = String(choice.dataset["shape"] === now);
    });
    const byName = now === "bars" || now === "pie";
    part(".across").textContent = byName ? "Group by" : "Across";
    const named = columns.map(({ name }, i) => new Option(name, String(i)));
    x.replaceChildren(
      ...named.filter((_, i) => now !== "points" || columns[i]?.kind !== "text"),
      new Option("Row number", String(ROWS)),
    );
    x.value = String(setup.x);
    order.value = setup.largest ? "largest" : "rows";
    part(".ordered").hidden = !byName;

    const single = now === "pie" || now === "points";
    const title = element("legend", "", now === "points" ? "Up" : "Values");
    const offered = columns.flatMap(({ kind }, i) => (kind === "number" ? [i] : []));
    if (now !== "points" && !grouped) {
      offered.push(ROWS);
    }
    const full = setup.ys.length >= MAX_SERIES;
    values.replaceChildren(
      title,
      ...offered.map((column) => {
        const input = document.createElement("input");
        input.type = single ? "radio" : "checkbox";
        input.name = "plot-value";
        input.value = String(column);
        input.checked = setup.ys.includes(column);
        input.disabled = !single && !input.checked && full;
        const label = element("label");
        label.append(input, column === ROWS ? "Number of rows" : (columns[column]?.name ?? ""));
        label.title = input.disabled ? `At most ${String(MAX_SERIES)} at once` : "";
        return label;
      }),
    );
  }

  function change(next: Setup): void {
    setup = next;
    choose();
    chart.draw(taken, setup);
  }

  function open(from: Taken, first: Setup): void {
    taken = from;
    setup = first;
    choose();
    dialog.showModal();
    chart.draw(taken, setup);
    part("[aria-pressed=true]").focus();
  }

  button.addEventListener("click", () => {
    const from = take(grid);
    if (from) {
      open(from, suggest(from.columns));
    }
  });
  dialog.addEventListener("click", (event) => {
    const target = event.target as HTMLElement;
    const to = target.closest<HTMLElement>("[data-shape]")?.dataset["shape"];
    if (target === dialog || target.closest(".close")) {
      dialog.close();
    } else if (to !== undefined) {
      change(reshape(setup, to as Shape, taken.columns));
    }
  });
  dialog.addEventListener("close", () => {
    // A million values are not kept for nothing.
    taken = { columns: [], rows: [], covered: "" };
    chart.clear();
  });
  x.addEventListener("change", () => {
    const to = Number(x.value);
    change({ ...setup, x: to, largest: taken.columns[to]?.kind === "text" });
  });
  order.addEventListener("change", () => {
    change({ ...setup, largest: order.value === "largest" });
  });
  values.addEventListener("change", (event) => {
    const { value } = event.target as HTMLInputElement;
    const checked = [...values.querySelectorAll<HTMLInputElement>("input:checked")];
    change({ ...setup, ys: checked.map((input) => Number(input.value)) });
    values.querySelector<HTMLElement>(`input[value="${value}"]`)?.focus();
  });
  dialog.addEventListener("keydown", (event) => {
    // Or it would undo a change that is out of sight.
    if (event.key.toLowerCase() === "z") {
      event.stopPropagation();
    }
  });
  return open;
}
