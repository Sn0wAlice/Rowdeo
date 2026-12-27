import assert from "node:assert/strict";
import { test } from "node:test";
import { done, question, type Subject } from "../src/asking.ts";

const table: Subject = {
  kind: "table",
  path: ["shop", "public", "orders"],
  detail: "12 MB",
  connection: "Production",
  language: "sql",
};
const sql = 'DROP TABLE "public"."orders"';

test("names the object, the connection, what is lost and the statement", () => {
  const asked = question({ type: "drop" }, table, { sql, notes: ["Its indexes go with it."] });
  assert.deepEqual(asked, {
    message: "Drop the table “orders”?",
    detail: [
      "Connection: Production\nIn: shop › public\nSize: 12 MB",
      "It is deleted with all its rows. This cannot be undone.",
      "Its indexes go with it.",
      sql,
    ].join("\n\n"),
    button: "Drop Table",
  });
});

test("speaks of what the database has", () => {
  const review = { sql, notes: [] };
  const collection: Subject = { ...table, path: ["shop", "orders"], language: "mongodb" };
  const empty = question({ type: "empty" }, collection, review);
  assert.equal(empty.button, "Empty Collection");
  assert.match(empty.detail, /All its documents are deleted\. This cannot be undone\./);

  const view: Subject = { ...table, kind: "view", path: ["paid"], detail: null };
  const drop = question({ type: "drop" }, view, review);
  assert.equal(drop.message, "Drop the view “paid”?");
  assert.doesNotMatch(drop.detail, /rows|In:|Size:/);
  assert.match(drop.detail, /cannot be undone/);

  const kept: Subject = { ...view, kind: "materializedView" };
  assert.equal(question({ type: "drop" }, kept, review).button, "Drop Materialized View");
});

test("a new name is in the question and in the answer", () => {
  const rename = { type: "rename", name: "sales" } as const;
  const asked = question(rename, table, { sql, notes: [] });
  assert.equal(asked.message, "Rename the table “orders” to “sales”?");
  assert.doesNotMatch(asked.detail, /undone/);
  assert.equal(done(rename, table), "Renamed “orders” to “sales” on Production.");
});
