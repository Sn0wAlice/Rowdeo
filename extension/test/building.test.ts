import assert from "node:assert/strict";
import { test } from "node:test";
import type { DraftValue, Summary } from "../src/messages.ts";
import {
  answerText,
  draftOf,
  groupsText,
  linked,
  namesOf,
  sortable,
  summariesOf,
  toggled,
  unjoined,
  valueText,
  withColumns,
  withoutTable,
  type State,
  type Table,
} from "../webview/building.ts";

const table = (name: string, on: [string, number, string][] | null = null): Table => ({
  path: ["shop", name],
  columns: ["id", "name"].map((name) => ({ name, typeName: "text", filter: null })),
  days: true,
  join: on && {
    on: on.map(([here, to, there]) => ({ here, to, there })),
    keepAll: false,
    guessed: false,
  },
});
const value = (table: number, column: string, summary: Summary | null = null): DraftValue => ({
  type: "column",
  table,
  column,
  summary,
});
const state = (tables: Table[], more: Partial<State> = {}): State => ({
  ...{ tables, columns: [], conditions: [], sorts: [], limit: 100 },
  ...more,
});
const equal = { choice: "equal", first: "1", second: "" } as const;

test("each table has a name of its own, as in the statement", () => {
  const paths = ["orders", "Orders", "users", "orders"].map((name) => ({ path: ["s", name] }));
  assert.deepEqual(namesOf(paths), ["orders", "Orders_2", "users", "orders_3"]);
});

test("a column dropped on another one joins the later table", () => {
  const two = state([table("a"), table("b")]);
  assert.equal(unjoined(two), 1);
  const [here, there] = [
    { table: 1, column: "id" },
    { table: 0, column: "name" },
  ];
  for (const joined of [linked(two, here, there), linked(two, there, here)]) {
    assert.deepEqual(joined.tables[1]?.join?.on, [{ here: "id", to: 0, there: "name" }]);
    assert.equal(unjoined(joined), -1);
    // Again, it changes nothing.
    assert.deepEqual(linked(joined, here, there), joined);
  }
  assert.equal(linked(two, here, { table: 1, column: "name" }), two);
});

test("what the user joins replaces a guess, and adds to a key", () => {
  const own = table("b", [["id", 0, "id"]]);
  const names = [
    { table: 0, column: "name" },
    { table: 1, column: "name" },
  ] as const;
  const pairs = (guessed: boolean): number | undefined => {
    const join = own.join && { ...own.join, guessed };
    const next = linked(state([table("a"), { ...own, join }]), ...names).tables[1]?.join;
    assert.equal(next?.guessed, false);
    return next.on.length;
  };
  assert.equal(pairs(true), 1);
  assert.equal(pairs(false), 2);
});

test("a table goes with all that is said of it", () => {
  const three = state(
    [
      table("a"),
      table("b", [["id", 0, "id"]]),
      table("c", [
        ["id", 0, "id"],
        ["name", 1, "name"],
      ]),
    ],
    {
      columns: [value(0, "id"), value(1, "id"), value(2, "id", "count"), { type: "rows" }],
      conditions: [0, 1, 2].map((table) => ({ table, column: "id", answer: equal })),
      sorts: [1, 0].map((table) => ({ value: value(table, "id"), descending: true })),
    },
  );
  const left = withoutTable(three, 1);
  assert.deepEqual(left.tables[1]?.join?.on, [{ here: "id", to: 0, there: "id" }]);
  assert.deepEqual(left.columns, [value(0, "id"), value(1, "id", "count"), { type: "rows" }]);
  assert.deepEqual(
    left.conditions.map(({ table }) => table),
    [0, 1],
  );
  assert.deepEqual(left.sorts, [{ value: value(0, "id"), descending: true }]);
  // The next one comes first, and what was joined to the old one is not joined any more.
  const first = withoutTable(three, 0);
  assert.equal(first.tables[0]?.join, null);
  assert.deepEqual(first.tables[1]?.join?.on, [{ here: "name", to: 0, there: "name" }]);
  assert.equal(unjoined(withoutTable(state([table("a"), table("b"), table("c")]), 0)), 1);
});

test("only what is shown can sort", () => {
  const all = state([table("a")], { sorts: [{ value: value(0, "name"), descending: false }] });
  assert.equal(sortable(all).length, 2);
  assert.equal(toggled(all, { table: 0, column: "name" }).sorts.length, 1);
  const other = toggled(all, { table: 0, column: "id" });
  assert.deepEqual([other.sorts, sortable(other)], [[], [value(0, "id")]]);
  const twice = withColumns(all, [value(0, "id"), value(0, "id"), value(0, "id", "sum")]);
  assert.equal(sortable(twice).length, 2);
  // Out with its summaries.
  assert.deepEqual(toggled(twice, { table: 0, column: "id" }).columns, []);
});

test("says what a row stands for", () => {
  const names = ["a", "b"];
  const text = (...columns: DraftValue[]): string => groupsText(state([], { columns }), names);
  assert.equal(text(value(0, "id")), "");
  assert.equal(text({ type: "rows" }), "One row for all of them.");
  assert.equal(text(value(1, "id"), value(0, "id", "sum")), "One row for each b.id.");
  assert.equal(valueText(value(0, "id", "sum"), names), "Sum of a.id");
  assert.equal(valueText(value(0, "id", "sum"), ["a"]), "Sum of id");
});

test("offers the summaries that a column can have", () => {
  const filter = { name: "a", equals: true, contains: true };
  assert.ok(summariesOf({ ...filter, measure: "number" }).includes("sum"));
  assert.ok(!summariesOf({ ...filter, measure: "time" }).includes("average"));
  assert.deepEqual(summariesOf({ ...filter, measure: "other" }), ["count"]);
  assert.deepEqual(summariesOf(null), ["count"]);
});

test("a condition reads as a sentence", () => {
  const text = (choice: Parameters<typeof answerText>[0]["choice"], first = "", second = "") =>
    answerText({ choice, first, second });
  assert.equal(text("equal"), "is an empty text");
  assert.equal(text("different", "x"), "is not x");
  assert.equal(text("between", "1", "5"), "is between 1 and 5");
  assert.equal(text("between", "1"), "is at least 1");
  assert.equal(text("dates", "", "2024-02-29"), "is on or before 2024-02-29");
  assert.equal(text("today"), "is today");
  assert.equal(text("week"), "is in the last 7 days");
});

test("the draft has what the driver needs, and nothing of the page", () => {
  const two = state([table("a"), table("b", [["id", 0, "id"]])], {
    conditions: [{ table: 1, column: "id", answer: equal }],
  });
  assert.deepEqual(draftOf(two), {
    tables: [
      { path: ["shop", "a"], join: null },
      { path: ["shop", "b"], join: { keepAll: false, on: [{ here: "id", to: 0, there: "id" }] } },
    ],
    columns: [],
    conditions: [{ table: 1, column: "id", test: { type: "equal", value: "1" } }],
    sorts: [],
    limit: 100,
  });
});
