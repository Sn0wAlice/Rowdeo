import assert from "node:assert/strict";
import { test } from "node:test";
import type { Relation } from "../src/messages.ts";
import { hint, invitation, leading, nameOf, wantedBy } from "../src/relations.ts";

const path = ["db", "shop", "orders"];
const relation = (table: string, columns: string[], others: string[], more = {}): Relation => ({
  path: ["db", "shop", table],
  ...{ incoming: false, guessed: false },
  columns,
  others,
  ...more,
});
const customer = relation("customers", ["customer_id"], ["id"]);
const batch = relation("batches", ["region", "code"], ["r", "c"]);
const lines = relation("lines", ["id"], ["order_id"], { incoming: true });
const guess = relation("visits", ["id"], ["order_id"], { incoming: true, guessed: true });
const all = [customer, batch, lines, guess];
const columns = ["id", "customer_id", "region", "code"].map((name, i) => ({
  name,
  typeName: `t${String(i)}`,
}));

test("a link leads somewhere when all of its columns have a value", () => {
  const from = (row: (string | null)[], column: string | null = null): Relation[] =>
    leading(all, columns, row, column);
  assert.deepEqual(from(["1", "2", "3", "x"]), all);
  assert.deepEqual(from(["1", null, "3", null]), [lines, guess]);
  // An empty text is a value.
  assert.deepEqual(from(["1", "2", "3", ""], "code"), [batch]);
  assert.deepEqual(from(["1", "2", "3", "x"], "nope"), []);
  // The grid may not have the column.
  assert.deepEqual(leading(all, columns.slice(0, 1), ["1"], null), [lines, guess]);
});

test("the other table is asked for the values of the row, by its own names", () => {
  assert.deepEqual(wantedBy(batch, columns, ["1", "2", "3", "x"]), {
    columns: [
      { name: "r", typeName: "t2" },
      { name: "c", typeName: "t3" },
    ],
    row: ["3", "x"],
  });
});

test("a guess is always said to be one", () => {
  assert.equal(hint([customer], path), "Refers to customers.id");
  assert.equal(hint([batch], path), "Refers to batches (r, c)");
  assert.equal(
    hint([lines, guess], path),
    "Referred to by lines.order_id\nNot declared, guessed from the names: referred to by visits.order_id",
  );
  assert.match(hint(Array<Relation>(8).fill(lines), path), /\nand 3 more$/);
  assert.equal(invitation([guess], path), "Perhaps related: visits (guessed)");
  assert.equal(invitation([customer], path), "Go to the related rows of customers");
  assert.equal(invitation([lines, guess], path), "Choose among 2 related tables");
});

test("a table that is not next to this one has a longer name", () => {
  assert.equal(nameOf(customer, path), "customers");
  assert.equal(nameOf(customer, ["db", "public", "orders"]), "shop.customers");
  assert.equal(nameOf({ ...customer, path: ["customers"] }, ["orders"]), "customers");
});
