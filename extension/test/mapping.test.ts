import assert from "node:assert/strict";
import { test } from "node:test";
import { fieldType, matchColumns, tableName } from "../webview/mapping.ts";

test("puts each column in the one with its name", () => {
  assert.deepEqual(
    matchColumns(["id", "ID", "first_name", "age"], ["First Name", "ID", "id"]),
    [2, 1, 0, -1],
  );
  // One column of the source goes to one place.
  assert.deepEqual(matchColumns(["a", "A"], ["a"]), [0, -1]);
});

test("keeps the type that a field has, when its documents agree", () => {
  const known = [
    { name: "a", typeName: "int" },
    { name: "b", typeName: "mixed" },
  ];
  const types = ["a", "b", "c"].map((name) => fieldType(name, "long", known));
  assert.deepEqual(types, ["int", "long", "long"]);
});

test("names a table after its file", () => {
  assert.equal(tableName("Sales 2024.v2.csv.gz"), "Sales 2024.v2");
  assert.equal(tableName("orders"), "orders");
  assert.equal(tableName(".csv"), ".csv");
});
