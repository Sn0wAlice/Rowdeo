// Where the tables of a diagram go, and what is drawn of them. The page, the pictures and the PDF
// draw the same shapes.

import type { Diagram, DiagramField, DiagramLink } from "../src/messages.ts";
import { cut, measure } from "./lettering.ts";

/** What the cards show: every column, those of the keys and the links, or none. */
export type Detail = "all" | "keys" | "names";

export interface View {
  detail: Detail;
  guesses: boolean;
  /** Only this table, and those linked to it. */
  around: number | null;
}

export interface Card {
  /** Its place in the tables of the diagram. */
  at: number;
  title: string;
  outside: boolean;
  rows: DiagramField[];
  /** Columns that the card does not show. */
  left: number;
  x: number;
  y: number;
  width: number;
  height: number;
}

export interface Edge {
  link: DiagramLink;
  /** Start, two control points and end: x then y. */
  curve: number[];
}

export interface Picture {
  cards: Card[];
  edges: Edge[];
  width: number;
  height: number;
}

/** What a colour is for. Each theme, and the paper, have their own. */
export type Tone = "text" | "muted" | "line" | "card" | "link" | "guess";

export type Shape =
  | { type: "box"; x: number; y: number; width: number; height: number }
  | { type: "text"; x: number; y: number; text: string; size: number; bold: boolean; tone: Tone }
  | { type: "curve"; points: number[]; tone: Tone; dashed: boolean }
  | { type: "arrow"; points: number[]; tone: Tone };

const WIDTH = 230;
const HEAD = 28;
const ROW = 18;
const PAD = 10;
const SIZE = 12;
/** Between two columns of cards, where the links are seen. */
const ACROSS = 90;
const DOWN = 24;
const MARGIN = 24;
/** A card with more columns than that shows its keys, its links, then the first ones. */
const MOST_ROWS = 40;
/** How much wider than high a diagram should be: like a screen. */
const SHAPE = 1.6;

/** A big schema starts with less, to be read as a whole. */
export const startingDetail = (tables: number): Detail =>
  tables > 400 ? "names" : tables > 40 ? "keys" : "all";

export const nameOf = (path: readonly string[], outside: boolean): string =>
  path.slice(outside ? -2 : -1).join(".");

export function shownLinks({ links }: Diagram, { guesses, around }: View): DiagramLink[] {
  const wanted = links.filter(({ guessed }) => guesses || !guessed);
  if (around === null) {
    return wanted;
  }
  const near = new Set([around]);
  for (const { from, to } of wanted) {
    if (from === around || to === around) {
      near.add(from).add(to);
    }
  }
  return wanted.filter(({ from, to }) => near.has(from) && near.has(to));
}

function cardOf(diagram: Diagram, at: number, detail: Detail, linked: Set<string>): Card {
  const { path, columns, outside } = diagram.tables[at] ?? { path: [], columns: [], outside: true };
  const main = columns.filter(({ key, name }) => key || linked.has(name));
  let rows = detail === "all" ? columns : detail === "keys" ? main : [];
  if (rows.length > MOST_ROWS) {
    const kept = new Set([...new Set([...main, ...columns])].slice(0, MOST_ROWS));
    rows = columns.filter((column) => kept.has(column));
  }
  const left = columns.length - rows.length;
  const lines = rows.length + (detail !== "names" && left > 0 ? 1 : 0);
  return {
    ...{ at, title: nameOf(path, outside), outside, rows, left },
    ...{ x: 0, y: 0, width: WIDTH, height: HEAD + (lines > 0 ? lines * ROW + PAD / 2 : 0) },
  };
}

interface Block {
  cards: Card[];
  width: number;
  height: number;
}

/** One above the other, in as many columns as it takes. */
function stack(cards: Card[], most: number): Card[][] {
  const columns: Card[][] = [];
  let used = Infinity;
  for (const card of cards) {
    if (used + card.height > most) {
      columns.push([]);
      used = 0;
    }
    columns.at(-1)?.push(card);
    used += card.height + DOWN;
  }
  return columns;
}

/**
 * Tables that links hold together. The one with the most links is in the middle, and the others go
 * away from it on both sides, the nearest ones first: so links stay short.
 */
function block(cards: Card[], near: Map<number, Set<number>>): Block {
  const byPlace = new Map(cards.map((card) => [card.at, card]));
  const degree = ({ at }: Card): number => near.get(at)?.size ?? 0;
  const middle = cards.reduce((most, card) => (degree(card) > degree(most) ? card : most));
  const area = cards.reduce((sum, card) => sum + (WIDTH + ACROSS) * (card.height + DOWN), 0);
  // Two of any height fit: or a table right next to the middle one would hide behind another.
  const tallest = Math.max(...cards.map(({ height }) => height));
  const most = Math.max(tallest * 2 + DOWN, Math.sqrt(area / SHAPE));

  const seen = new Set([middle.at]);
  const next = (from: Card[]): Card[] =>
    from.flatMap(({ at }) =>
      [...(near.get(at) ?? [])].flatMap((other) => {
        const card = byPlace.get(other);
        if (!card || seen.has(other)) {
          return [];
        }
        seen.add(other);
        return [card];
      }),
    );
  const first = next([middle]);
  // The second half goes left. A table that both sides lead to goes where it is found first.
  const half = Math.ceil(first.length / 2);
  let steps = [first.slice(0, half), first.slice(half)];
  const sides: [Card[], Card[]] = [[], []];
  while (steps.some((step) => step.length > 0)) {
    for (const [index, side] of sides.entries()) {
      side.push(...(steps[index] ?? []));
    }
    steps = steps.map(next);
  }
  const [right, left] = sides;
  const columns = [...stack(left, most).reverse(), [middle], ...stack(right, most)];
  const heights = columns.map((column) =>
    column.reduce((sum, { height }) => sum + height + DOWN, -DOWN),
  );
  const height = Math.max(...heights);
  for (const [index, column] of columns.entries()) {
    let y = (height - (heights[index] ?? 0)) / 2;
    for (const card of column) {
      card.x = index * (WIDTH + ACROSS);
      card.y = y;
      y += card.height + DOWN;
    }
  }
  return { cards, width: columns.length * (WIDTH + ACROSS) - ACROSS, height };
}

export function arrange(diagram: Diagram, view: View): Picture {
  const links = shownLinks(diagram, view);
  const near = new Map<number, Set<number>>();
  const linked = new Map<number, Set<string>>();
  for (const { from, columns, to, others } of links) {
    for (const [at, other, names] of [
      [from, to, columns],
      [to, from, others],
    ] as const) {
      near.set(at, (near.get(at) ?? new Set()).add(other));
      linked.set(at, new Set([...(linked.get(at) ?? []), ...names]));
    }
  }
  const cards = diagram.tables.flatMap(({ outside }, at) => {
    const wanted = near.has(at) || (view.around === null ? !outside : at === view.around);
    return wanted ? [cardOf(diagram, at, view.detail, linked.get(at) ?? new Set())] : [];
  });

  const byPlace = new Map(cards.map((card) => [card.at, card]));
  const seen = new Set<number>();
  const blocks: Block[] = [];
  const alone: Block[] = [];
  for (const card of cards) {
    if (seen.has(card.at)) {
      continue;
    }
    seen.add(card.at);
    // It grows while it is read.
    const together = [card];
    for (const { at } of together) {
      for (const other of near.get(at) ?? []) {
        const found = byPlace.get(other);
        if (found && !seen.has(other)) {
          seen.add(other);
          together.push(found);
        }
      }
    }
    (together.length > 1 ? blocks : alone).push(block(together, near));
  }
  blocks.sort((a, b) => b.cards.length - a.cards.length);
  // Those of a same height leave no holes.
  alone.sort((a, b) => a.height - b.height);
  const all = [...blocks, ...alone];

  // In rows, like words.
  const area = all.reduce((sum, one) => sum + (one.width + ACROSS) * (one.height + DOWN * 2), 0);
  const line = Math.max(...all.map(({ width }) => width), Math.sqrt(area * SHAPE));
  let [x, y, tallest, width] = [0, 0, 0, 0];
  for (const [index, one] of all.entries()) {
    if (x > 0 && (x + one.width > line || index === blocks.length)) {
      y += tallest + DOWN * 2;
      [x, tallest] = [0, 0];
    }
    for (const card of one.cards) {
      card.x += x + MARGIN;
      card.y += y + MARGIN;
    }
    x += one.width + (one.cards.length > 1 ? ACROSS : DOWN);
    tallest = Math.max(tallest, one.height);
    width = Math.max(width, ...one.cards.map((card) => card.x + card.width - MARGIN));
  }
  const edges = links.flatMap((link) => {
    const [from, to] = [byPlace.get(link.from), byPlace.get(link.to)];
    return from && to ? [{ link, curve: curveOf(link, from, to) }] : [];
  });
  // Links between tables of the last column go around them.
  const furthest = Math.max(0, ...edges.flatMap(({ curve }) => [curve[2] ?? 0, curve[4] ?? 0]));
  return {
    ...{ cards, edges, width: Math.max(width + MARGIN * 2, furthest) },
    height: y + tallest + MARGIN * 2,
  };
}

/** The middle of the row of a column, or of the name when the card does not show it. */
function height(card: Card, column: string | undefined): number {
  const row = card.rows.findIndex(({ name }) => name === column);
  return card.y + (row < 0 ? HEAD / 2 : HEAD + (row + 0.5) * ROW);
}

function curveOf({ columns, others }: DiagramLink, from: Card, to: Card): number[] {
  const [start, end] = [height(from, columns[0]), height(to, others[0])];
  const goesRight = to.x > from.x;
  // In the same column, it leaves and comes back on the right.
  const sameColumn = to.x === from.x;
  const x1 = goesRight || sameColumn ? from.x + from.width : from.x;
  const x2 = goesRight ? to.x : to.x + to.width;
  const bend = sameColumn
    ? Math.min(ACROSS - 10, 30 + Math.abs(end - start) / 8)
    : Math.min(160, Math.max(40, Math.abs(x2 - x1) / 2));
  const [out, back] = [goesRight || sameColumn ? bend : -bend, goesRight ? -bend : bend];
  return [x1, start, x1 + out, start, x2 + back, end, x2, end];
}

export function edgeShapes({ link, curve }: Edge): Shape[] {
  const tone = link.guessed ? "guess" : "link";
  const [x = 0, y = 0] = curve.slice(-2);
  const side = (curve.at(-4) ?? 0) < x ? -8 : 8;
  return [
    { type: "curve", points: curve, tone, dashed: link.guessed },
    { type: "arrow", points: [x, y, x + side, y - 4, x + side, y + 4], tone },
  ];
}

export function cardShapes({ title, outside, rows, left, x, y, width, height }: Card): Shape[] {
  const inside = width - PAD * 2;
  const text = (text: string, x: number, y: number, tone: Tone, bold = false): Shape => ({
    ...{ type: "text", x, y, text, size: SIZE, bold, tone },
  });
  const shapes: Shape[] = [
    { type: "box", x, y, width, height },
    text(cut(title, inside, SIZE, true), x + PAD, y + 18, outside ? "muted" : "text", true),
  ];
  if (height > HEAD) {
    const line = [
      x,
      y + HEAD - 2,
      x,
      y + HEAD - 2,
      x + width,
      y + HEAD - 2,
      x + width,
      y + HEAD - 2,
    ];
    shapes.push({ type: "curve", points: line, tone: "line", dashed: false });
  }
  for (const [index, { name, typeName, key }] of rows.entries()) {
    const base = y + HEAD + index * ROW + 13;
    // The name matters more: the type has what it leaves, or a third.
    const type = cut(typeName, Math.max(inside / 3, inside - measure(name, SIZE, key) - 8), SIZE);
    const room = inside - measure(type, SIZE) - (type === "" ? 0 : 8);
    shapes.push(text(cut(name, room, SIZE, key), x + PAD, base, "text", key));
    if (type !== "") {
      shapes.push(text(type, x + width - PAD - measure(type, SIZE), base, "muted"));
    }
  }
  if (height > HEAD && left > 0) {
    shapes.push(text(`${String(left)} more`, x + PAD, y + HEAD + rows.length * ROW + 13, "muted"));
  }
  return shapes;
}

/** What a picture must say by itself: the page is not there to explain it. */
export function legend(
  title: string,
  { sampled }: Diagram,
  { cards, edges }: Picture,
  { around }: View,
): string[] {
  const guessed = edges.some(({ link }) => link.guessed);
  const declared = edges.some(({ link }) => !link.guessed);
  const middle = cards.find(({ at }) => at === around);
  return [
    middle ? `${title}: ${middle.title} and the tables linked to it` : title,
    ...(declared ? ["Solid line: declared in the database."] : []),
    ...(guessed ? ["Dashed line: not declared, guessed from the names."] : []),
    ...(cards.some(({ rows }) => rows.some(({ key }) => key)) ? ["Bold: primary key."] : []),
    ...(sampled ? ["Nothing declares the fields: these are those of the first documents."] : []),
  ];
}

/** Everything, with the legend under it: what leaves the page. */
export function wholeShapes(
  picture: Picture,
  words: string[],
): { shapes: Shape[]; width: number; height: number } {
  const shapes = [...picture.edges.flatMap(edgeShapes), ...picture.cards.flatMap(cardShapes)];
  const widest = Math.max(...words.map((line) => measure(line, SIZE, true)));
  shapes.push(
    ...words.map((text, index): Shape => ({
      ...{ type: "text", x: MARGIN, y: picture.height + 6 + index * ROW, text, size: SIZE },
      ...{ bold: index === 0, tone: index === 0 ? "text" : "muted" },
    })),
  );
  return {
    shapes,
    width: Math.ceil(Math.max(picture.width, widest + MARGIN * 2)),
    height: Math.ceil(picture.height + words.length * ROW + MARGIN),
  };
}
