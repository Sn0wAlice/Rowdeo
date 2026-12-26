import assert from "node:assert/strict";
import { test } from "node:test";
import {
  covers,
  describe,
  reshape,
  ROWS,
  seriesOf,
  slices,
  suggest,
  thin,
  tickLabels,
  ticks,
  timeOf,
  timeTicks,
} from "../webview/chart.ts";
import { add, exact, write } from "../webview/exact.ts";

const sum = (...texts: string[]): string =>
  write(texts.map((text) => exact(text) ?? assert.fail(text)).reduce(add));

test("adds without losing a digit", () => {
  assert.equal(sum("12345678901234567890", "1"), "12345678901234567891");
  assert.equal(sum("0.1", "0.2"), "0.3");
  assert.equal(sum("-1.05", "1"), "-0.05");
  assert.equal(sum("1.10", "2.2"), "3.30");
  assert.equal(sum("1e3", "2.5e-3"), "1000.0025");
  assert.equal(sum("-0.5", ".5"), "0.0");
  for (const text of ["", ".", "-", "abc", "1e9999", "NaN", "Infinity", "1 000", "0x10"]) {
    assert.equal(exact(text), undefined, text);
  }
});

const rows = [
  ["1", "paid", "12345678901234567890", "2024-01-02"],
  ["2", "late", "0.10", "2024-01-01"],
  ["3", "paid", "1", null],
  ["4", null, null, "2024-01-03"],
  ["5", "", "-2", "infinity"],
];
const columns = describe(["id", "status", "amount", "day"], rows);

test("reads the kind of a column in its values", () => {
  assert.deepEqual(
    columns.map(({ kind }) => kind),
    ["number", "text", "number", "time"],
  );
  const [code, mixed, nothing] = describe(
    ["", "", ""],
    [
      ["007", "1", null],
      ["12", "x", null],
    ],
  );
  assert.deepEqual([code?.kind, mixed?.kind, nothing?.kind], ["text", "text", "text"]);
});

test("adds up the rows of a bar, exactly", () => {
  const setup = { shape: "bars", x: 1, ys: [2, ROWS], largest: true } as const;
  const { names, groups, empty } = seriesOf(columns, rows, { ...setup, ys: [...setup.ys] });
  assert.deepEqual(names, ["Sum of amount", "Rows"]);
  assert.equal(empty, 0);
  assert.deepEqual(
    groups.map(({ label, values }) => [label, ...values.map((value) => value?.text)]),
    [
      ["paid", "12345678901234567891", "2"],
      // As the server wrote it, when there is nothing to add.
      ["late", "0.10", "1"],
      ["(empty text)", "-2", "1"],
      ["NULL", undefined, "1"],
    ],
  );
});

test("puts lines in the order of time, and says what is missing", () => {
  const setup = { shape: "lines", x: 3, ys: [2], largest: false } as const;
  const { names, groups, empty } = seriesOf(columns, rows, { ...setup, ys: [2] });
  assert.deepEqual(names, ["amount"]);
  assert.deepEqual(
    groups.map(({ label }) => label),
    ["2024-01-01", "2024-01-02", "2024-01-03"],
  );
  // No day, no end, and no amount: the line stops there.
  assert.equal(empty, 3);
  assert.equal(groups[2]?.values[0], undefined);
});

test("compares times of different zones", () => {
  const times = [["2024-01-01 12:00:00+02"], ["2024-01-01 11:00:00+00"], ["2024-01-01 09:30:00Z"]];
  const setup = { shape: "lines" as const, x: 0, ys: [ROWS], largest: false };
  const { groups } = seriesOf(describe(["at"], times), times, setup);
  assert.deepEqual(
    groups.map(({ label }) => label),
    ["2024-01-01 09:30:00Z", "2024-01-01 12:00:00+02", "2024-01-01 11:00:00+00"],
  );
  assert.equal(groups[1]?.at, Date.UTC(2024, 0, 1, 12));
  assert.ok(Number.isNaN(timeOf("2024")));
});

test("suggests a chart that fits the columns", () => {
  const of = (names: string[], ...some: string[][]): unknown => {
    const { shape, x, ys } = suggest(describe(names, some));
    return [shape, x, ...ys];
  };
  assert.deepEqual(of(["id", "day", "n"], ["1", "2024-01-01", "5"], ["2", "2024-01-02", "6"]), [
    "lines",
    1,
    2,
  ]);
  assert.deepEqual(of(["id", "status"], ["1", "a"], ["2", "b"]), ["bars", 1, ROWS]);
  assert.deepEqual(of(["user_id", "w", "h"], ["1", "5", "7"], ["2", "6", "8"]), ["points", 1, 2]);
  assert.deepEqual(of(["n"], ["1"], ["2"]), ["lines", ROWS, 0]);
  const points = reshape({ shape: "bars", x: 1, ys: [ROWS], largest: true }, "points", columns);
  assert.deepEqual([points.x, ...points.ys], [2, 0]);
});

test("the slices of a pie make the whole", () => {
  const many = Array.from({ length: 10 }, (_, i) => [`v${String(i)}`, i === 9 ? "0" : "0.1"]);
  const setup = { shape: "pie" as const, x: 0, ys: [1], largest: true };
  const { groups } = seriesOf(describe(["v", "n"], many), many, setup);
  const pie = slices(groups, 7);
  assert.equal(pie.total, "0.9");
  assert.equal(pie.slices.length, 8);
  const other = pie.slices[7];
  assert.deepEqual([other?.label, other?.values[0]?.text], ["Other (2 values)", "0.2"]);
  // One more would only hide a name.
  assert.equal(slices(groups, 8).slices[8]?.label, "v8");
});

test("never presents some rows as all of them", () => {
  const all = { read: 1000, of: 1000, selected: false, complete: true, which: "" };
  assert.equal(covers(all), "All 1,000 rows");
  const some = { ...all, complete: false, which: " that match the filter" };
  assert.equal(covers(some), "Only the 1,000 loaded rows that match the filter: there may be more");
  assert.equal(covers({ ...all, read: 10 }), "Only the first 10 of 1,000 rows");
  assert.equal(covers({ ...all, of: 1, read: 1, selected: true }), "The only selected row");
});

test("axes have round numbers", () => {
  assert.deepEqual(ticks(0, 0.3, 3), [0, 0.1, 0.2, 0.3]);
  assert.deepEqual(ticks(-7, 12, 4), [-5, 0, 5, 10]);
  assert.deepEqual(ticks(3, 3, 4), [3]);
  assert.deepEqual(tickLabels([1_000_001, 1_000_002]), ["1.000001M", "1.000002M"]);
  assert.deepEqual(tickLabels([0, 0.5, 1]), ["0", "0.5", "1"]);
  const labels = (from: string, to: string, count: number): string[] =>
    timeTicks(timeOf(from), timeOf(to), count).map(({ label }) => label);
  assert.deepEqual(labels("2024-01-15", "2024-04-02", 4), ["2024-02", "2024-03", "2024-04"]);
  assert.deepEqual(labels("2024-01-01 22:00", "2024-01-02 02:00", 4), [
    ...["22:00", "23:00", "2024-01-02"],
    ...["01:00", "02:00"],
  ]);
  assert.deepEqual(labels("1999-05-01", "2024-01-01", 5), ["2000", "2005", "2010", "2015", "2020"]);
  assert.deepEqual(labels("2024-01-01", "2024-01-01", 5), ["00:00:00"]);
});

test("a thinned line keeps its peaks", () => {
  const points = Array.from({ length: 10_000 }, (_, i) => ({ x: i / 1000, y: i === 5500 ? 9 : 0 }));
  const kept = thin(points);
  assert.ok(kept.length <= 40);
  assert.ok(kept.some(({ y }) => y === 9));
  assert.deepEqual([kept[0], kept.at(-1)], [points[0], points.at(-1)]);
});

test("the largest comes first, even when floats cannot tell", () => {
  const rows = [
    ["late", "10283950524728396093620"],
    ["new", "10283950524728396094453"],
  ];
  const columns = describe(["status", "big"], rows);
  const { groups } = seriesOf(columns, rows, { shape: "bars", x: 0, ys: [1], largest: true });
  assert.deepEqual(
    groups.map(({ label }) => label),
    ["new", "late"],
  );
});

test("large numbers that are close still have an axis", () => {
  const found = ticks(9007199254741000, 9007199254741300, 3);
  assert.equal(found.length, 4);
  assert.equal(new Set(tickLabels(found)).size, 4);
});
