import assert from "node:assert/strict";
import { test } from "node:test";
import type { Exploration, Part } from "../src/messages.ts";
import { coverage, findings, label, lookOf, makeup, share, statsOf } from "../webview/stats.ts";

const total = (name: string, count: number): Part => [name, null, null, String(count), null];
const value = (text: string, count: number): Part => ["value", text, null, String(count), "f"];
const bin = (low: number, count: number): Part => [
  "bin",
  `2024-01-0${String(low)} 00:00:00`,
  `2024-01-0${String(low + 1)} 00:00:00`,
  String(count),
  "f",
];
const column = (
  name: string,
  measure: Exploration["columns"][number]["measure"],
): Exploration["columns"][number] => ({ name, typeName: "", measure });

test("never presents some rows as all of them", () => {
  const of = (scope: Exploration["scope"], rows: number, filtered = false): string => {
    const { text, partial } = coverage({ scope, total: 1_500_000, columns: [] }, rows, filtered);
    assert.equal(partial, !text.startsWith("All "));
    return text;
  };
  assert.equal(of({ type: "whole" }, 1), "All 1 row");
  assert.equal(of({ type: "whole" }, 1200, true), "All 1,200 rows that match the filter");
  const sample = { type: "sample", rows: 100_000 } as const;
  assert.equal(of(sample, 98_730), "Sample: 98,730 rows read at random, out of about 1.5M");
  assert.match(of(sample, 12, true), /^Sample: 12 matching rows among about 100K read/);
  const first = { type: "first", rows: 100 } as const;
  assert.match(of(first, 100), /^Only the first 100 rows, out of/);
  const among = { type: "among", rows: 100_000 } as const;
  assert.match(of(among, 0, true), /^0 matching rows among the first 100K rows, out of/);
  // The server had no more: these are all the rows.
  assert.equal(of(first, 99), "All 99 rows");
});

test("rounds without hiding that there are some, or not all", () => {
  assert.deepEqual(
    [share(0, 0), share(1, 1_000_000), share(999_999, 1_000_000), share(1, 3), share(1, 1)],
    ["0%", "<0.1%", ">99.9%", "33%", "100%"],
  );
  assert.equal(share(5, 100), "5%");
  const amount = column("amount", "number");
  assert.equal(label(amount, "9007199254740993"), "9,007,199,254,740,993");
  assert.equal(label(amount, "0.123456789"), "0.12346");
  assert.equal(label(amount, "NaN"), "NaN");
  assert.equal(label(amount, "-0.00000000000000000001"), "-1.000e-20");
  assert.equal(label(column("at", "time"), "2024-01-01 00:00:00+00"), "2024-01-01");
  assert.equal(label(column("at", "time"), "2024-01-01 10:00:00"), "2024-01-01 10:00:00");
});

test("draws what tells the most", () => {
  const few = statsOf([
    total("filled", 9),
    total("distinct", 2),
    value("1", 8),
    bin(1, 8),
    bin(2, 1),
  ]);
  assert.equal(lookOf(column("n", "number"), few), "values");
  assert.equal(lookOf(column("at", "time"), few), "bins");
  const unique = statsOf([total("filled", 99), total("distinct", 99), value("a", 1)]);
  assert.equal(lookOf(column("email", "value"), unique), "none");
  assert.equal(lookOf(column("doc", "other"), statsOf([total("rows", 1)])), "none");
});

test("says what a field is when it is not the same everywhere", () => {
  const type = (name: string, count: number): Part => ["type", name, null, String(count), null];
  const of = (...parts: Part[]): string => makeup(statsOf([total("rows", 200), ...parts]));
  assert.equal(of(), "");
  assert.equal(of(type("string", 200)), "");
  assert.equal(
    of(type("string", 98), type("missing", 100), type("null", 2), total("empty", 4)),
    "missing 50% · null 1% · empty 2%",
  );
  assert.equal(of(type("int", 150), type("string", 50)), "int 75% · string 25%");
});

test("finds a peak, a breakdown and a correlation, and only clear ones", () => {
  const columns = [column("at", "time"), column("kind", "value")];
  const uneven = [
    statsOf([total("rows", 100), ...[10, 10, 60, 10, 10].map((n, i) => bin(i + 1, n))]),
    statsOf([total("rows", 100), total("distinct", 3), value("buy", 80), value("view", 15)]),
  ];
  const pair: Part = ["correlation", "a", "b", "-0.91", null];
  assert.deepEqual(findings(columns, uneven, [pair]), [
    {
      text: "at peaks from 2024-01-03 to 2024-01-04: 60% of the rows, 3.0 times the average",
      column: 0,
    },
    { text: "80% of the rows have “buy” in kind", column: 1 },
    { text: "b falls when a rises: correlation -0.91" },
  ]);
  const even = [
    statsOf([total("rows", 100), ...[20, 20, 20, 20, 20].map((n, i) => bin(i + 1, n))]),
    statsOf([total("rows", 100), total("distinct", 2), value("buy", 52), value("view", 48)]),
  ];
  assert.deepEqual(findings(columns, even, [["correlation", "a", "b", "0.2", null]]), []);
});
