import assert from "node:assert/strict";
import { test } from "node:test";
import type { CombinedSource } from "../src/messages.ts";
import { distinctNames } from "../src/names.ts";
import { guessPairs, joinColumns, originName, stackColumns } from "../webview/combining.ts";

const source = (name: string, columns: string[], key: string[] = []): CombinedSource => ({
  name,
  connection: "c",
  readOnly: true,
  columns: columns.map((name) => ({ name, typeName: "text" })),
  key,
  header: null,
});

test("guesses the columns that link two sources", () => {
  const guess = (left: CombinedSource, right: CombinedSource): string[] =>
    guessPairs(left, right).map(({ left, right }) => `${String(left)}-${String(right)}`);
  const orders = source("public.orders", ["id", "customer_id", "day"], ["id"]);
  const customers = source("demo.customers", ["name", "id"], ["id"]);
  assert.deepEqual(guess(orders, customers), ["1-1"]);
  assert.deepEqual(guess(customers, orders), ["1-1"]);
  // A file has no key.
  assert.deepEqual(guess(orders, source("Customers.csv (2)", ["ID", "name"])), ["1-0"]);
  assert.deepEqual(guess(orders, source("book.xlsx › categories", ["id"])), ["0-0"]);
  // The whole key, or the first name that both have.
  const lines = source("lines", ["order", "line", "price"], ["order", "line"]);
  assert.deepEqual(guess(source("a", ["price", "Line", "order"]), lines), ["1-1", "2-0"]);
  assert.deepEqual(guess(source("a", ["price", "line"]), lines), ["0-2"]);
  assert.deepEqual(guess(source("a", ["x"]), source("b", ["y"])), []);
});

test("gives every column of a join a name of its own", () => {
  const names = (...sources: CombinedSource[]): string[] =>
    joinColumns(sources).map(({ name }) => name);
  assert.deepEqual(names(source("a", ["id", "x"]), source("b", ["id", "y"])), [
    "id (a)",
    "x",
    "id (b)",
    "y",
  ]);
  assert.deepEqual(names(source("a", ["id"]), source("a", ["id"])), ["id (a)", "id (a (2))"]);
  assert.deepEqual(distinctNames(["a", "a (2)", "a"]), ["a", "a (2)", "a (3)"]);
});

test("stacks the columns by name", () => {
  const stacked = stackColumns([
    source("a", ["id", "name"]),
    source("b", ["Name", "extra"]),
    source("c", ["extra", "id"]),
  ]);
  assert.deepEqual(stacked, [
    { name: "id", from: [0, null, 1] },
    { name: "name", from: [1, 0, null] },
    { name: "extra", from: [null, 1, 0] },
  ]);
  assert.equal(originName(["id", "source"]), "source (2)");
});
