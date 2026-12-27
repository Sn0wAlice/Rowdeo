import assert from "node:assert/strict";
import { test } from "node:test";
import { excerpt, excerpts } from "../src/excerpt.ts";
import type { ComparedSide } from "../src/messages.ts";
import { changesTo, firstKind, pairColumns, summary } from "../webview/differences.ts";

const side = (names: string[], key: string[] = []): ComparedSide => ({
  name: "t",
  connection: "c",
  readOnly: true,
  columns: names.map((name) => ({ name, typeName: "text" })),
  key,
  sync: null,
});

test("pairs the columns, and takes a key that both sides have", () => {
  const pairs = (left: ComparedSide, right: ComparedSide): string[] =>
    pairColumns(left, right).map(
      ({ left, right, key }) => `${String(left)}-${String(right)}${key ? " key" : ""}`,
    );
  const names = ["id", "name", "alone"];
  assert.deepEqual(pairs(side(names, ["id"]), side(["Name", "ID"])), ["0-1 key", "1-0"]);
  assert.deepEqual(pairs(side(names), side(["id", "name"], ["name"])), ["0-0", "1-1 key"]);
  // Half of a key tells nothing apart.
  assert.deepEqual(pairs(side(names, ["id", "alone"]), side(["id"])), ["0-0"]);
  assert.deepEqual(pairs(side(["a"]), side(["b"])), []);
});

test("counts what each direction changes", () => {
  const counts = { onlyLeft: 1, onlyRight: 2, changed: 3, same: 1200 };
  assert.deepEqual(changesTo("right", counts), { insert: 1, update: 3, delete: 2 });
  assert.deepEqual(changesTo("left", counts), { insert: 2, update: 3, delete: 1 });
  assert.equal(firstKind({ ...counts, changed: 0 }), "onlyLeft");
  assert.deepEqual(summary(counts), ["6 differences", "1,200 rows the same on both sides"]);
  const none = { onlyLeft: 0, onlyRight: 0, changed: 0, same: 1 };
  assert.equal(firstKind(none), undefined);
  assert.deepEqual(summary(none), ["No differences", "1 row the same on both sides"]);
});

test("shows long values from where they differ", () => {
  assert.equal(excerpt(null), null);
  assert.equal(excerpt(""), "");
  assert.equal(excerpt("x".repeat(201)), `${"x".repeat(200)}…`);
  assert.deepEqual(excerpts("a", null), ["a", null]);
  const same = "s".repeat(500);
  const [left, right] = excerpts(`${same}LEFT`, `${same}RIGHT`);
  assert.equal(left, `…${"s".repeat(20)}LEFT`);
  assert.equal(right, `…${"s".repeat(20)}RIGHT`);
  assert.deepEqual(excerpts(same, same), [excerpt(same), excerpt(same)]);
  // Never half of a character.
  const crabs = "🦀".repeat(300);
  for (const cut of excerpts(`${crabs}a`, `x${crabs}`)) {
    assert.ok(cut?.isWellFormed());
  }
  assert.ok(excerpts(`${crabs}a`, `${crabs}b`).every((cut) => cut?.isWellFormed()));
});
