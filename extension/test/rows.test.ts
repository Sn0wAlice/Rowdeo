import assert from "node:assert/strict";
import { test } from "node:test";
import { Rows, visibleRows } from "../webview/rows.ts";

test("finds a row in any batch", () => {
  const rows = new Rows([]);
  for (let start = 0; start < 100; start += 10) {
    const batch = Array.from({ length: 10 }, (_, i) => [String(start + i), null]);
    rows.add(JSON.stringify(batch), batch.length);
    rows.add("[]", 0);
  }
  assert.equal(rows.count, 100);
  for (const index of [0, 9, 10, 55, 99, 3, 70]) {
    assert.deepEqual(rows.get(index), [String(index), null]);
  }
  assert.deepEqual(new Rows([]).get(0), []);
});

test("tells a missing field from null and from an empty text", () => {
  const rows = new Rows([]);
  rows.add('[["1",null],["2",null],["3",""]]', 3, [[1, 1]]);
  assert.deepEqual(
    [0, 1, 2].map((index) => rows.get(index)[1]),
    [null, undefined, ""],
  );
});

test("reaches the first and the last row, whatever their number", () => {
  for (const count of [1, 30, 1_000_000, 1_363_637, 50_000_000]) {
    const [rowHeight, viewHeight] = [22, 300];
    const start = visibleRows(count, rowHeight, 0, viewHeight);
    assert.equal(start.first, 0);
    assert.ok(start.height <= 30_000_000);
    const bottom = Math.max(0, start.height - viewHeight);
    const end = visibleRows(count, rowHeight, bottom, viewHeight);
    assert.equal(end.last, count);
    // The last row is above the bottom of the view.
    assert.ok(end.top + (count - end.first) * rowHeight <= bottom + Math.max(viewHeight, 0) + 1);
  }
  assert.deepEqual(visibleRows(0, 22, 0, 300), { height: 0, first: 0, last: 0, top: 0 });
});
