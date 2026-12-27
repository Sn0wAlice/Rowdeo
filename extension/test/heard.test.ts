import assert from "node:assert/strict";
import { test } from "node:test";
import { channelsIn, Heard, KEPT, timeOf } from "../webview/heard.ts";

test("channels are separated by commas, and quotes keep the odd ones whole", () => {
  assert.deepEqual(channelsIn(" orders, Stock ,, orders"), ["orders", "Stock"]);
  assert.deepEqual(channelsIn('"a, b" , "say ""hi""", " c "'), ["a, b", 'say "hi"', " c "]);
  assert.deepEqual(channelsIn('it"s, "open'), ['it"s', '"open']);
  assert.deepEqual(channelsIn(' , ,""'), []);
});

test("a time is the one of this machine", () => {
  assert.equal(timeOf(new Date(2026, 0, 2, 3, 4, 5, 6)), "2026-01-02 03:04:05.006");
});

const COLUMNS = ["number", "channel", "payload"].map((name) => ({ name, typeName: "text" }));
const messages = (from: number, to: number): string[][] =>
  Array.from({ length: to - from + 1 }, (_, i) => [
    String(from + i),
    "orders",
    `m${String(from + i)}`,
  ]);

test("a gap in the numbers is what was missed, and a new listening goes on from the last one", () => {
  const heard = new Heard();
  heard.begin(COLUMNS);
  assert.deepEqual(
    heard.columns.map(({ name }) => name),
    ["received", "channel", "payload"],
  );
  heard.add(messages(1, 2), "now");
  heard.add(messages(6, 6), "later");
  assert.deepEqual([heard.count, heard.missed, heard.label(2)], [3, 3, "6"]);
  assert.deepEqual(heard.get(2), ["later", "orders", "m6"]);
  heard.begin(COLUMNS);
  heard.add(messages(1, 1), "now");
  assert.deepEqual([heard.missed, heard.label(3)], [3, "7"]);
  heard.clear();
  heard.add(messages(2, 2), "now");
  assert.deepEqual([heard.count, heard.missed, heard.label(0)], [1, 0, "8"]);
});

test("the oldest messages make room for the new ones", () => {
  const heard = new Heard();
  heard.begin(COLUMNS);
  assert.equal(heard.add(messages(1, KEPT + 999), "now"), 0);
  assert.equal(heard.add(messages(KEPT + 1000, KEPT + 1000), "now"), 1000);
  assert.deepEqual([heard.count, heard.dropped, heard.missed], [KEPT, 1000, 0]);
  assert.equal(heard.label(0), "1,001");
});
