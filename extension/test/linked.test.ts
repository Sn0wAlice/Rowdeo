import assert from "node:assert/strict";
import { test } from "node:test";
import { Agreements, identityOf, isOld, listOf, markOf, parseLinks } from "../src/linked.ts";
import type { Block, Connection } from "../src/messages.ts";
import { parseDocument, type Kept } from "../src/rdeo.ts";

/** Each text is the settings of a block, whose query is its place unless it is given. */
function read(...texts: [settings: string, sql?: string][]): Block[] {
  const blocks = texts.map(
    ([settings, sql], i) =>
      `\`\`\`rowdeo\nconnection: A\n${settings}\n\n${sql ?? `select ${String(i)}`}\n\`\`\``,
  );
  return parseDocument(blocks.join("\n\n")).blocks;
}
const errors = (blocks: Block[]): string[] => blocks.map(({ error }) => error ?? "");

test("the values of a block are read", () => {
  assert.deepEqual(parseLinks("ids = failed.customer_id, :days=late-ones.the day"), {
    links: [
      { parameter: "ids", from: "failed", column: "customer_id" },
      { parameter: "days", from: "late-ones", column: "the day" },
    ],
    error: null,
  });
  for (const text of ["ids", "ids = failed", "ids = failed.", "1 = a.b", "a = b.c,", "a b = c.d"]) {
    assert.match(parseLinks(text).error ?? "", /cannot be read/, text);
  }
  assert.match(parseLinks("a = b.c, a = b.d").error ?? "", /there twice/);
});

test("blocks run after those they need, wherever they are", () => {
  const blocks = read(
    ["values: c = middle.c"],
    ["name: middle\nvalues: a = top.a, b = other.b"],
    ["name: other\nvalues: a = top.a"],
    ["name: top"],
  );
  assert.deepEqual(errors(blocks), ["", "", "", ""]);
  assert.deepEqual(
    blocks.map(({ first }) => first),
    [[3, 2, 1], [3, 2], [3], []],
  );
});

test("what never can run is said, and stops the blocks after it", () => {
  const [a, b, c, d] = errors(
    read(
      ["name: a\nvalues: x = b.x"],
      ["name: b\nvalues: x = a.x"],
      ["name: c\nvalues: x = a.x"],
      ["name: alone"],
    ),
  );
  assert.match(a ?? "", /wait for each other: a → b → a/);
  assert.match(b ?? "", /wait for each other/);
  assert.match(c ?? "", /"a" cannot run/);
  assert.equal(d, "");
  assert.match(errors(read(["name: a\nvalues: x = a.x"]))[0] ?? "", /a → a/);
  assert.match(errors(read(["values: x = nope.x"]))[0] ?? "", /No block is called "nope"/);
  const twice = errors(read(["name: a"], ["name: a"], ["values: x = a.x"]));
  assert.match(twice[0] ?? "", /Several blocks are called "a"/);
  assert.match(twice[1] ?? "", /Several blocks/);
  assert.match(twice[2] ?? "", /cannot run/);
  assert.match(errors(read(["name: a b"]))[0] ?? "", /cannot be the name/);
});

test("the key follows the queries before, and never changes without links", () => {
  const key = (sql: string, column = "x"): string | undefined =>
    read(["name: a", sql], [`values: x = a.${column}`, "same"])[1]?.key;
  assert.equal(key("select 1"), key("select 1"));
  assert.notEqual(key("select 1"), key("select 2"));
  assert.notEqual(key("select 1"), key("select 1", "y"));
  // Answers kept by the versions before have this one.
  const known = "810de81bbca5f123c682619b0af0932958e626cdd3fad8334bb112049c136f2d";
  assert.equal(read(["title: T", "select 1"])[0]?.key, known);
  assert.equal(read(["name: a", "select 1"])[0]?.key, known);
});

const link = { parameter: "ids", from: "failed", column: "id" };

test("a list has each value once, without NULL, and is never cut", () => {
  const answer = (rows: (string | null)[], columns = ["id"], complete = true): string[] =>
    listOf({ columns, rows: rows.map((value) => [value]), complete }, link).values;
  assert.deepEqual(answer(["2", null, "1", "2", ""]), ["2", "1", ""]);
  assert.equal(
    listOf({ columns: ["id"], rows: [["1"], ["1"], [null]], complete: true }, link).note,
    'Looked for 1 value of id from "failed", without 1 repeated and 1 NULL',
  );
  assert.deepEqual(answer([null]), []);
  assert.deepEqual(answer([]), []);
  const many = (count: number): string[] => Array.from({ length: count }, (_, i) => String(i));
  assert.equal(answer([...many(1000), ...many(1000)]).length, 1000);
  assert.throws(
    () => answer(many(1001)),
    /1,001 different values.*1,000 at most\nNothing was sent/,
  );
  assert.throws(() => answer(["1"], ["id"], false), /more rows than a document reads/);
  assert.throws(() => answer(["1"], ["ID", "b"]), /no column called "id"\nIt has ID, b/);
  assert.throws(() => answer(["1"], ["id", "id"]), /several columns/);
});

test("a result is old once a block before it has run again", () => {
  const blocks = read(["name: a"], ["name: b\nvalues: x = a.x"], ["values: x = b.x"]);
  const kept = (id: string, index: number, from?: string[]): Kept => ({
    ...{ id, index, connection: "A", at: 0, complete: true, columns: [], rows: [], title: "" },
    key: blocks[index]?.key ?? "",
    ...(from && { from }),
  });
  const old = (answers: (Kept | undefined)[]): boolean[] =>
    blocks.map((_, index) => isOld(blocks, answers, index));
  const [a, b, c] = [kept("a", 0), kept("b", 1, ["a"]), kept("c", 2, ["b", "a"])];
  assert.deepEqual(old([a, b, c]), [false, false, false]);
  assert.deepEqual(old([kept("a2", 0), b, c]), [false, true, true]);
  assert.deepEqual(old([a, kept("b2", 1, ["a"]), c]), [false, false, true]);
  assert.deepEqual(old([undefined, b, undefined]), [false, false, false]);
});

test("the agreement ends with any change to the queries, the link or the connections", async () => {
  const shop: Connection = {
    ...{ id: "1", name: "Shop", driver: "postgres", host: "a", port: 1, user: "u" },
    ...{ tls: "verify", readOnly: true },
  };
  const mark = (sql = "select 1", from = shop, column = "id", document = "file:///a"): string => {
    const [source, target] = read(["name: a", sql], [`values: ids = a.${column}`]);
    assert.ok(source && target);
    const used = { ...link, column };
    return markOf(document, used, [source, target], [identityOf(from), "other"]);
  };
  const { name, ...rest } = shop;
  assert.equal(mark(), mark("select 1", { ...rest, name }));
  const others = [
    mark("select 2"),
    mark("select 1", { ...shop, host: "b" }),
    mark("select 1", { ...shop, id: "2" }),
    mark("select 1", { ...shop, name: "Renamed" }),
    mark("select 1", { ...shop, database: "d" }),
    mark("select 1", shop, "email"),
    mark("select 1", shop, "id", "file:///b"),
  ];
  assert.equal(new Set([mark(), ...others]).size, 8);

  const stored = new Map<string, string[]>();
  const memory = {
    get: (key: string) => stored.get(key),
    update: (key: string, value: string[]) => {
      stored.set(key, value);
      return Promise.resolve();
    },
  };
  const agreements = new Agreements(memory);
  assert.equal(agreements.has(mark()), false);
  await agreements.add([mark()]);
  assert.equal(new Agreements(memory).has(mark()), true);
  assert.equal(agreements.has(mark("select 2")), false);
  await agreements.add(Array.from({ length: 1000 }, (_, i) => String(i)));
  assert.equal(agreements.has(mark()), false);
  await agreements.clear();
  assert.equal(agreements.has("999"), false);
});
