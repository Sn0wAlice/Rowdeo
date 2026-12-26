import assert from "node:assert/strict";
import { test } from "node:test";
import type { Block } from "../src/messages.ts";
import { calendarOf } from "../webview/calendar.ts";
import { ROWS, seriesOf } from "../webview/chart.ts";
import { pictureOf, type Drawn } from "../webview/picture.ts";

const NAMES = ["day", "country", "orders", "total"];
const DATA = [
  ["2024-01-01 23:30:00+01", "FR", "2", "9007199254740993.10"],
  ["2024-01-01 10:00:00+01", "BE", "1", "0.05"],
  ["2024-01-03", "FR", "4", null],
];
type Settings = Partial<Pick<Block, "chart" | "x" | "y" | "order">>;
const draw = (settings: Settings, names = NAMES, rows: (string | null)[][] = DATA): Drawn =>
  pictureOf({ chart: null, x: null, y: null, order: null, ...settings }, names, rows, true);
const setup = (settings: Settings): unknown => {
  const drawn = draw(settings);
  return drawn.type === "chart" ? drawn.setup : drawn;
};
const error = (settings: Settings, names = NAMES, rows = DATA): string => {
  const drawn = draw(settings, names, rows);
  return drawn.type === "error" ? drawn.text : "";
};

test("the first column goes across, and the numbers go up", () => {
  assert.deepEqual(setup({ chart: "lines" }), { shape: "lines", x: 0, ys: [2, 3], largest: false });
  assert.deepEqual(setup({ chart: "bars", x: "Country", y: "total, orders" }), {
    ...{ shape: "bars", x: 1, ys: [3, 2], largest: true },
  });
  assert.deepEqual(setup({ chart: "donut", x: "country", order: "rows" }), {
    ...{ shape: "pie", x: 1, ys: [2], largest: false },
  });
  assert.deepEqual(setup({ chart: "bars", x: "country", y: "rows" }), {
    ...{ shape: "bars", x: 1, ys: [ROWS], largest: true },
  });
  assert.deepEqual(setup({ chart: "points", x: "orders", y: "total" }), {
    ...{ shape: "points", x: 2, ys: [3], largest: false },
  });
});

test("a block that cannot be drawn says why", () => {
  assert.match(
    error({ chart: "bars", x: "city" }),
    /no column called "city"\nThe query returns day/,
  );
  assert.match(error({ chart: "pie", y: "orders, total" }), /draws one column/);
  assert.match(error({ chart: "bars", y: "country" }), /"country" does not hold numbers/);
  assert.match(error({ chart: "points", x: "country", y: "total" }), /two columns of numbers/);
  assert.match(error({ chart: "calendar", x: "country" }), /needs a column of dates/);
  assert.match(error({ chart: "calendar" }, ["a"], [["1"]]), /needs a column of dates/);
  assert.match(error({ chart: "bars" }, NAMES, []), /no rows/);
});

test("numbers keep every digit", () => {
  const number = (text: string | null): string => {
    const drawn = draw({ chart: "number" }, ["n"], [[text]]);
    return drawn.type === "number" ? drawn.text : "";
  };
  assert.equal(number("-9007199254740993.1000"), "-9,007,199,254,740,993.1000");
  assert.equal(number("123"), "123");
  assert.equal(number("1234.5678"), "1,234.5678");
  assert.equal(number("12345e10"), "12345e10");
  assert.equal(number("2024-01-01"), "2024-01-01");
  assert.equal(number(null), "NULL");
});

test("a table shows its first rows, and says so", () => {
  const rows = Array.from({ length: 300 }, (_, i) => [String(i)]);
  const drawn = draw({ chart: "table" }, ["n"], rows);
  assert.ok(drawn.type === "table");
  assert.equal(drawn.rows.length, 200);
  assert.equal(drawn.covered, "All 300 rows · Only the first 200 are shown");
});

test("a calendar adds up the rows of a day, exactly", () => {
  const drawn = draw({ chart: "calendar", y: "total" });
  assert.ok(drawn.type === "chart");
  const { columns, rows } = drawn.taken;
  const { groups } = seriesOf(columns, rows, drawn.setup);
  assert.equal(groups[0]?.values[0]?.text, "9007199254740993.15");
  const { days, strips, weeks } = calendarOf(groups);
  assert.deepEqual([strips, weeks], [1, 1]);
  assert.deepEqual(
    days.map(({ name, group, level, weekday }) => [name, group, level, weekday]),
    [
      ["Mon, Jan 1, 2024", 0, 4, 0],
      ["Tue, Jan 2, 2024", undefined, 0, 1],
      ["Wed, Jan 3, 2024", 1, 0, 2],
    ],
  );
});

test("a calendar has a strip per year, and an end", () => {
  const at = (day: string, size: number) => ({
    ...{ label: day, at: Date.parse(day), rows: 1 },
    values: [{ text: String(size), size }],
  });
  const two = calendarOf([at("2023-06-01", 1), at("2024-12-31", 4)]);
  assert.equal(two.strips, 2);
  assert.equal(two.since, "");
  assert.equal(two.days.at(-1)?.at, 1);
  assert.equal(two.days.at(-1)?.week, 52);
  assert.equal(
    new Set(
      two.days.map(({ at: s, week, weekday }) => `${String(s)} ${String(week)} ${String(weekday)}`),
    ).size,
    two.days.length,
  );
  const long = calendarOf([at("0001-01-01", 9), at("2024-12-31", 4)]);
  assert.equal(long.strips, 10);
  assert.ok(long.days.length <= 3710);
  assert.equal(long.days[0]?.weekday, 0);
  assert.notEqual(long.since, "");
  assert.equal(long.days.at(-1)?.level, 4);
  assert.equal(calendarOf([at("1969-12-31", 1)]).days[0]?.weekday, 2);
  // "Jan 2026" is wider than the four weeks before February.
  const months = calendarOf([at("2026-01-01", 1), at("2026-04-01", 1)]).days;
  assert.deepEqual(
    months.flatMap(({ month }) => month || []),
    ["Jan 2026", "Mar", "Apr"],
  );
});
