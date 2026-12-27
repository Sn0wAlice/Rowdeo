import assert from "node:assert/strict";
import { test } from "node:test";
import { matchColumns, tableName } from "../webview/mapping.ts";

test("puts each column in the one with its name", () => {
  assert.deepEqual(
    matchColumns(["id", "ID", "first_name", "age"], ["First Name", "ID", "id"]),
    [2, 1, 0, -1],
  );
  // One column of the source goes to one place.
  assert.deepEqual(matchColumns(["a", "A"], ["a"]), [0, -1]);
});

test("names a table after its file", () => {
  assert.equal(tableName("Sales 2024.v2.csv.gz"), "Sales 2024.v2");
  assert.equal(tableName("orders"), "orders");
  assert.equal(tableName(".csv"), ".csv");
});
