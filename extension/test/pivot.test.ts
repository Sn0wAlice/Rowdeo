import assert from "node:assert/strict";
import { test } from "node:test";
import { describe, ROWS, seriesOf } from "../webview/chart.ts";
import { divide, exact, write } from "../webview/exact.ts";
import {
  fieldOf,
  firstPivot,
  headOf,
  place,
  tableOf,
  toChart,
  type Field,
  type How,
  type Pivot,
} from "../webview/pivot.ts";

const names = ["id", "city", "status", "amount", "day"];
const rows = [
  ["1", "Lyon", "paid", "9007199254740993.10", "2024-01-05"],
  ["2", "Lyon", "late", "0.20", "2024-01-06"],
  ["3", "Paris", "paid", "0.10", "2024-02-01"],
  ["4", null, "paid", null, "2024-02-02"],
  ["5", "Lyon", "paid", "1.0", "2023-12-31"],
  ["6", "Paris", "paid", "NaN", "2024-02-02"],
];
const columns = describe(names, rows);
const field = (column: number, how: How = "count"): Field => ({ column, how, by: "value" });
const pivot = (some: Partial<Pivot>): Pivot => ({
  ...{ rows: [], columns: [], values: [], largest: false },
  ...some,
});

test("groups, crosses and adds up without losing a digit", () => {
  const setup = pivot({ rows: [field(1)], columns: [field(2)], values: [field(3, "sum")] });
  const table = tableOf(columns, rows, setup);
  assert.deepEqual(table.rows.map(headOf), ["Lyon", "Paris", "NULL"]);
  assert.deepEqual(table.columns.map(headOf), ["late", "paid"]);
  const [lyon, paris, none] = table.rows;
  const [late, paid] = table.columns;
  assert.equal(table.cell(lyon, paid, 0), "9007199254740994.10");
  assert.equal(table.cell(lyon, late, 0), "0.20");
  assert.equal(table.cell(paris, late, 0), undefined);
  assert.equal(table.cell(none, paid, 0), undefined);
  assert.equal(table.cell(undefined, undefined, 0), "9007199254740994.40");
  assert.equal(table.skipped, 1);
});

test("totals come from the rows, not from the cells", () => {
  const values = [
    field(3, "average"),
    field(1, "distinct"),
    field(1),
    field(ROWS),
    field(4, "max"),
  ];
  const table = tableOf(columns, rows.slice(1), pivot({ rows: [field(2)], values }));
  const total = values.map((_, i) => table.cell(undefined, undefined, i));
  assert.deepEqual(total, ["0.43333333", "2", "4", "5", "2024-02-02"]);
  assert.equal(write(divide(exact("-10") ?? assert.fail(), 4)), "-2.5");
  assert.equal(write(divide(exact("-2") ?? assert.fail(), 3)), "-0.666667");
});

test("times are grouped by month, and lines sorted by size", () => {
  const month: Field = { ...field(4), by: "month" };
  const setup = pivot({ rows: [month], values: [field(ROWS)] });
  assert.deepEqual(tableOf(columns, rows, setup).rows.map(headOf), [
    ...["2023-12", "2024-01", "2024-02"],
  ]);
  const sorted = tableOf(columns, rows, { ...setup, largest: true });
  assert.deepEqual(sorted.rows.map(headOf), ["2024-02", "2024-01", "2023-12"]);
});

test("one number is one group, however it is written", () => {
  const some = [["1.0"], ["1.00"], ["10"], ["2"]];
  const table = tableOf(describe(["n"], some), some, pivot({ rows: [field(0)] }));
  assert.deepEqual(table.rows.map(headOf), ["1.0", "2", "10"]);
});

test("a field groups the rows once, and moves within its zone", () => {
  const [a, b, c] = [field(1), field(2), field(4)];
  const start = pivot({ rows: [a, b, c] });
  assert.deepEqual(place(start, a, "rows", 2, "rows").rows, [b, a, c]);
  assert.deepEqual(place(start, c, "rows", 0, "rows").rows, [c, a, b]);
  const moved = place(start, field(1), "columns");
  assert.deepEqual([moved.rows.length, moved.columns.length], [2, 1]);
  assert.equal(place(start, field(1), "values").rows.length, 3);
  assert.equal(place(start, field(ROWS), "rows"), start);
  assert.deepEqual(place(start, b, undefined).rows, [a, c]);
});

test("a first table, and its chart", () => {
  const setup = firstPivot(columns);
  assert.deepEqual(
    [setup.rows, setup.columns, setup.values].map((zone) => zone.map(({ column }) => column)),
    [[1], [2], [3]],
  );
  assert.equal(fieldOf(columns, 0).how, "distinct");
  const chart = toChart(columns, setup, tableOf(columns, rows, setup));
  assert.deepEqual(chart.names, ["city", "late", "paid"]);
  assert.deepEqual(chart.rows[0], ["Lyon", "0.20", "9007199254740994.10"]);
  assert.deepEqual(chart.rows[2], [null, null, null]);
  assert.deepEqual(chart.setup.ys, [1, 2]);
});

test("months keep the order of time in a chart, and only one measure is drawn", () => {
  const setup = pivot({
    rows: [{ ...field(4), by: "month" }],
    values: [field(ROWS), field(1)],
    largest: true,
  });
  const chart = toChart(columns, setup, tableOf(columns, rows, setup));
  assert.deepEqual(chart.setup.ys, [1]);
  const drawn = seriesOf(describe(chart.names, chart.rows), chart.rows, chart.setup);
  assert.deepEqual(
    drawn.groups.map(({ label }) => label),
    ["2023-12", "2024-01", "2024-02"],
  );
});

test("what the server will choose is not NULL", () => {
  const some = [
    ["a", "1"],
    [null, "2"],
    [undefined, "3"],
  ];
  const about = describe(["k", "v"], some);
  const setup = pivot({ rows: [field(0)], values: [field(1, "sum")] });
  const table = tableOf(about, some, setup);
  assert.deepEqual(
    table.rows.map((row) => [headOf(row), table.cell(row, undefined, 0)]),
    [
      ["a", "1"],
      ["NULL", "2"],
      ["DEFAULT", "3"],
    ],
  );
  const chart = toChart(about, setup, table);
  const drawn = seriesOf(describe(chart.names, chart.rows), chart.rows, chart.setup);
  assert.deepEqual(
    drawn.groups.map(({ label }) => label),
    ["a", "NULL", "DEFAULT"],
  );
});
