import assert from "node:assert/strict";
import { test } from "node:test";
import type { Diagram, DiagramLink } from "../src/messages.ts";
import {
  arrange,
  cardShapes,
  edgeShapes,
  legend,
  shownLinks,
  startingDetail,
  wholeShapes,
  type Picture,
  type View,
} from "../webview/arranging.ts";
import { cut, measure } from "../webview/lettering.ts";
import { pdf } from "../webview/pdf.ts";

const ALL: View = { detail: "all", guesses: true, around: null };
const column = (name: string, typeName = "bigint") => ({ name, typeName, key: name === "id" });
const link = (from: number, name: string, to: number, guessed = false): DiagramLink => ({
  ...{ from, columns: [name], to, others: ["id"], guessed },
});
const table = (name: string, ...columns: string[]) => ({
  ...{ path: ["db", "shop", name], columns: ["id", ...columns].map((one) => column(one)) },
  outside: false,
});
const shop: Diagram = {
  tables: [
    table("customers", "name", "sponsor_id"),
    table("orders", "customer_id", "country", "note"),
    table("reviews", "order_id"),
    table("settings", "value"),
    { path: ["db", "world", "countries"], columns: [column("code", "")], outside: true },
  ],
  links: [
    link(0, "sponsor_id", 0),
    link(1, "customer_id", 0),
    { ...link(1, "country", 4), others: ["code"] },
    link(2, "order_id", 1, true),
  ],
  sampled: false,
  unread: [],
};

const overlaps = ({ cards }: Picture): boolean =>
  cards.some((a, i) =>
    cards.some(
      (b, j) =>
        i < j &&
        a.x < b.x + b.width &&
        b.x < a.x + a.width &&
        a.y < b.y + b.height &&
        b.y < a.y + a.height,
    ),
  );
const inside = ({ cards, width, height }: Picture): boolean =>
  cards.every((c) => c.x >= 0 && c.y >= 0 && c.x + c.width <= width && c.y + c.height <= height);
const titles = ({ cards }: Picture): string[] => cards.map(({ title }) => title).sort();

test("every table has a place of its own", () => {
  const picture = arrange(shop, ALL);
  assert.deepEqual(titles(picture), [
    ...["customers", "orders", "reviews", "settings", "world.countries"],
  ]);
  assert.ok(!overlaps(picture) && inside(picture));
  assert.equal(picture.edges.length, 4);
});

test("a big schema stays readable, and does not take long", () => {
  const tables = Array.from({ length: 3000 }, (_, i) => table(`t${String(i)}`, "a_id", "b_id"));
  // A hub with 300 tables around it, a long chain, a ring, and tables without links.
  const links = tables.flatMap((_, i) =>
    i > 0 && i < 300
      ? [link(i, "a_id", 0)]
      : i > 300 && i < 1000
        ? [link(i, "a_id", i - 1), link(i, "b_id", 300 + ((i * 7) % 700))]
        : [],
  );
  const start = performance.now();
  const picture = arrange({ ...shop, tables, links }, ALL);
  assert.ok(performance.now() - start < 2000);
  assert.ok(inside(picture));
  assert.ok(!overlaps(picture));
  assert.ok(picture.width / picture.height < 6 && picture.height / picture.width < 3);
  assert.deepEqual([10, 100, 1000].map(startingDetail), ["all", "keys", "names"]);
});

test("a view hides the guesses, the other tables or the columns", () => {
  const declared = { ...ALL, guesses: false };
  assert.ok(shownLinks(shop, declared).every(({ guessed }) => !guessed));
  assert.equal(arrange(shop, declared).edges.length, 3);
  const around: View = { ...ALL, around: 2 };
  assert.deepEqual(titles(arrange(shop, around)), ["orders", "reviews"]);
  // A table without links is alone, not missing.
  assert.deepEqual(titles(arrange(shop, { ...ALL, around: 3 })), ["settings"]);

  const orders = (detail: View["detail"]) =>
    arrange(shop, { ...ALL, detail }).cards.find(({ title }) => title === "orders");
  assert.deepEqual(
    orders("keys")?.rows.map(({ name }) => name),
    ["id", "customer_id", "country"],
  );
  assert.equal(orders("keys")?.left, 1);
  assert.equal(orders("names")?.rows.length, 0);
});

test("a wide table shows its keys, its links and its first columns", () => {
  const names = Array.from({ length: 100 }, (_, i) => `c${String(i)}`);
  const wide = { ...shop, tables: [table("customers"), table("wide", ...names)] };
  const { cards } = arrange({ ...wide, links: [link(1, "c99", 0)] }, ALL);
  const card = cards.find(({ title }) => title === "wide");
  const rows = card?.rows.map(({ name }) => name) ?? [];
  assert.deepEqual([rows.length, rows[0], rows.at(-1), card?.left], [40, "id", "c99", 61]);
});

test("a guess never looks like a declared link", () => {
  const { edges } = arrange(shop, ALL);
  for (const edge of edges) {
    const [curve] = edgeShapes(edge);
    assert.ok(curve?.type === "curve");
    assert.equal(curve.dashed, edge.link.guessed);
    assert.equal(curve.tone, edge.link.guessed ? "guess" : "link");
  }
  const words = legend("shop", shop, arrange(shop, ALL), ALL).join("\n");
  assert.match(words, /Dashed line: not declared, guessed from the names\./);
  const declared: View = { ...ALL, guesses: false };
  assert.doesNotMatch(legend("shop", shop, arrange(shop, declared), declared).join("\n"), /Dashed/);
});

test("no text leaves its card", () => {
  const long = "W".repeat(300);
  const odd = { path: ["s", long], columns: [column(long, long)], outside: false };
  const [card] = arrange({ ...shop, tables: [odd], links: [] }, ALL).cards;
  assert.ok(card);
  for (const shape of cardShapes(card)) {
    if (shape.type === "text") {
      const end = shape.x + measure(shape.text, shape.size, shape.bold);
      assert.ok(shape.x >= card.x && end <= card.x + card.width, shape.text);
    }
  }
  assert.equal(cut("one\ntwo", 200, 12), "one two");
  assert.equal(cut("état", 200, 12), "état");
});

const COLORS = {
  ...{ text: "#000000", muted: "#555555", line: "#aaaaaa", card: "#ffffff" },
  ...{ link: "#3355aa", guess: "#777777" },
};

test("writes a PDF whose parts are where it says", () => {
  const tables = [table("été (1)"), table("表")];
  const picture = arrange({ ...shop, tables, links: [link(0, "id", 1, true)] }, ALL);
  const painted: string[] = [];
  const bytes = pdf("表", wholeShapes(picture, ["shop"]), COLORS, (text) => {
    painted.push(text);
    return { width: 2, height: 1, cover: Uint8Array.of(0, 255) };
  });
  // Only what the fonts of a reader lack is drawn.
  assert.deepEqual(painted, ["表"]);
  const text = Buffer.from(bytes).toString("latin1");
  assert.ok(text.startsWith("%PDF-1.4") && text.endsWith("%%EOF\n"));
  assert.ok(text.includes("<e974e9202831293e>".replace("3e>", ">")));
  assert.ok(text.includes("/Title <FEFF8868>"));
  const table_ = Number(/startxref\n(\d+)/.exec(text)?.[1]);
  assert.ok(text.slice(table_).startsWith("xref\n"));
  const offsets = [...text.slice(table_).matchAll(/^(\d{10}) 00000 n/gm)];
  assert.equal(offsets.length, 9);
  for (const [index, [, offset]] of offsets.entries()) {
    assert.ok(text.slice(Number(offset)).startsWith(`${String(index + 1)} 0 obj\n`));
  }
  for (const [, length, rest] of text.matchAll(/\/Length (\d+) >>\nstream\n([\s\S]*)/g)) {
    assert.ok(rest?.slice(Number(length)).startsWith("\nendstream"));
  }
});

test("a PDF never has a page that readers refuse", () => {
  const bytes = pdf("x", { shapes: [], width: 100_000, height: 500 }, COLORS, () => {
    throw new Error("nothing to paint");
  });
  assert.match(Buffer.from(bytes).toString("latin1"), /\/MediaBox \[0 0 14400 72\]/);
});
