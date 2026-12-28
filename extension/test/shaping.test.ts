import assert from "node:assert/strict";
import { test } from "node:test";
import { keysOf } from "../src/byTable.ts";
import { byPrefix, hiddenText, matcher, qualified, Shapes } from "../src/shaping.ts";

test("a filter keeps what it names and drops what it refuses", () => {
  const kept = (filter: string, ...path: string[]): boolean => matcher(filter)(path);
  assert.ok(kept("", "shop", "orders"));
  assert.ok(kept(" , ", "shop", "orders"));
  assert.ok(kept("ORD", "shop", "orders"));
  assert.ok(!kept("ord", "orders", "people"));
  assert.ok(kept("people, ord", "shop", "orders"));
  // With a star, the whole name.
  assert.ok(kept("ord*", "shop", "orders"));
  assert.ok(!kept("ord*", "shop", "old_orders"));
  assert.ok(kept("*_log", "shop", "big_log"));
  assert.ok(!kept("*_log", "shop", "big_logs"));
  // Everything but these.
  assert.ok(kept("!*_log", "shop", "orders"));
  assert.ok(!kept("!*_log", "shop", "big_log"));
  assert.ok(!kept("big, !*_log", "shop", "big_log"));
  assert.ok(kept("!", "shop", "orders"));
  // With a dot, the schema too, but a name may have one.
  assert.ok(kept("shop.*", "db", "shop", "orders"));
  assert.ok(!kept("shop.*", "shop", "audit", "orders"));
  assert.ok(!kept("!shop.*", "db", "shop", "orders"));
  assert.ok(kept("fs.files", "db", "fs.files"));
  // Nothing else has a meaning.
  assert.ok(!kept("o.ders", "shop", "orders"));
  assert.ok(kept("a(b", "shop", "a(b"));
});

const grouped = (...names: string[]): [string, string[]][] => {
  const { groups, alone } = byPrefix(names, (name) => name);
  return [...groups.map(({ label, items }): [string, string[]] => [label, items]), ["", alone]];
};

test("names that start the same way make a group", () => {
  assert.deepEqual(grouped("user", "order_b", "Order_a", "user_x", "log-1", "log-2"), [
    ["log-", ["log-1", "log-2"]],
    ["Order_", ["Order_a", "order_b"]],
    ["", ["user", "user_x"]],
  ]);
  // What every name starts with says nothing.
  assert.deepEqual(grouped("wp_post", "wp_user_a", "wp_user_b"), [
    ["wp_user_", ["wp_user_a", "wp_user_b"]],
    ["", ["wp_post"]],
  ]);
  assert.deepEqual(grouped("_a", "_b", "x_"), [["", ["_a", "_b", "x_"]]]);
  assert.deepEqual(grouped("a_b"), [["", ["a_b"]]]);
  assert.deepEqual(grouped("a_b", "a_b"), [["", ["a_b", "a_b"]]]);
  assert.deepEqual(grouped(), [["", []]]);
});

test("one database is not repeated before each table", () => {
  const one = [
    ["shop", "public", "a"],
    ["shop", "audit", "b"],
  ];
  assert.deepEqual(one.map(qualified(one)), ["public.a", "audit.b"]);
  const two = [...one, ["other", "public", "a"]];
  assert.equal(qualified(two)(["shop", "public", "a"]), "shop.public.a");
  assert.equal(qualified([["shop", "a"]])(["shop", "a"]), "shop.a");
  assert.equal(qualified([["a"]])(["a"]), "a");
});

test("a shape is kept for each connection, and goes away with it", async () => {
  const stored = new Map<string, unknown>();
  const shapes = new Shapes({
    get: <T>(key: string, otherwise: T) => (stored.get(key) as T | undefined) ?? otherwise,
    update: (key, value) => {
      stored.set(key, value);
      return Promise.resolve();
    },
  });
  assert.deepEqual(shapes.get("one"), { layout: "type", filter: "" });
  await shapes.set("one", { layout: "all" });
  await shapes.set("one", { filter: "ord" });
  assert.deepEqual(shapes.get("one"), { layout: "all", filter: "ord" });
  assert.deepEqual(shapes.get("two"), { layout: "type", filter: "" });
  assert.ok([...stored.keys()].every((key) => keysOf("one").includes(key)));
  await shapes.set("one", { layout: "type", filter: "" });
  assert.equal(stored.get("tree:one"), undefined);
  stored.set("tree:one", { layout: "circle", filter: "" });
  assert.equal(shapes.get("one").layout, "type");
});

test("says how many are hidden", () => {
  assert.equal(hiddenText(3, 2), "3 more hidden by the filter");
  assert.equal(hiddenText(1200, 0), "The filter hides all 1,200");
  assert.equal(hiddenText(1, 0), "The filter hides the only one");
});
