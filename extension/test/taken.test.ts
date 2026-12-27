import assert from "node:assert/strict";
import { test } from "node:test";
import { ROWS, seriesOf } from "../webview/chart.ts";
import type { Value } from "../webview/edits.ts";
import { headOf, tableOf, type Pivot } from "../webview/pivot.ts";
import { take, type Taken } from "../webview/taken.ts";

const cities: Value[][] = [["Paris"], [null], [undefined]];

function taken(absent?: string): Taken {
  const source = {
    columns: [{ name: "city", typeName: "string" }],
    count: cities.length,
    absent,
    get: (index: number) => cities[index] ?? [],
  };
  const viewer = { area: () => undefined };
  const found = take({
    source: () => source,
    viewer,
    scope: () => ({ complete: true, which: "" }),
  });
  assert.ok(found);
  return found;
}

test("charts and pivot tables count a missing field as NULL", () => {
  const { columns, rows } = taken("missing");
  const pivot: Pivot = {
    rows: [{ column: 0, how: "count", by: "value" }],
    columns: [],
    values: [{ column: ROWS, how: "count", by: "value" }],
    largest: false,
  };
  const heads = tableOf(columns, rows, pivot).rows.map(headOf);
  assert.deepEqual(heads.toSorted(), ["NULL", "Paris"]);
  const series = seriesOf(columns, rows, { shape: "bars", x: 0, ys: [ROWS], largest: false });
  assert.equal(series.empty, 0);
  const counted = series.groups.map(({ label, rows: count }) => [label, count]);
  assert.deepEqual(counted, [
    ["Paris", 1],
    ["NULL", 2],
  ]);
});

test("a value left to the server is not NULL", () => {
  assert.deepEqual(taken().rows, cities);
});
