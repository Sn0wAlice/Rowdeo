import assert from "node:assert/strict";
import { test } from "node:test";
import { complete, enumValues, type Catalog } from "../src/complete.ts";
import type { Node, Syntax } from "../src/messages.ts";

const POSTGRES: Syntax = {
  quote: '"',
  foldsCase: true,
  backslashEscapes: false,
  hashComments: false,
};
const MYSQL: Syntax = { quote: "`", foldsCase: false, backslashEscapes: true, hashComments: true };

const node = (kind: Node["kind"], name: string, detail: string | null = null): Node => ({
  kind,
  name,
  detail,
});
const TREE: Record<string, Node[]> = {
  "": [node("database", "app"), node("database", "other")],
  app: [node("schema", "public"), node("schema", "shop")],
  "app/public": [node("table", "users"), node("view", "Active Users"), node("table", "order")],
  "app/public/users": [
    node("column", "id", "integer not null"),
    node("column", "Full Name", "text"),
    node("column", "mood", "mood enum('sad', 'it''s ok')"),
  ],
  "app/shop": [node("table", "orders")],
  "app/shop/orders": [node("column", "id", "integer"), node("column", "total", "numeric")],
};
const catalog: Catalog = {
  syntax: POSTGRES,
  location: ["app", "public"],
  children: (path) => Promise.resolve(TREE[path.join("/")] ?? []),
};

/** `|` is the cursor. Returns the text after each suggestion is accepted, keywords left out. */
async function accepted(marked: string, using = catalog): Promise<string[]> {
  const at = marked.indexOf("|");
  const sql = marked.replace("|", "");
  const { start, end, items } = await complete(sql, at, using);
  return items
    .filter(({ kind }) => kind !== "keyword" && kind !== "function")
    .map(({ insert }) => sql.slice(0, start) + insert + sql.slice(end));
}
/** Only what is inserted. */
async function inserted(marked: string, using = catalog): Promise<string[]> {
  const { items } = await complete(marked.replace("|", ""), marked.indexOf("|"), using);
  return items
    .filter(({ kind }) => kind !== "keyword" && kind !== "function")
    .map(({ insert }) => insert);
}

const TABLES = ["users", '"Active Users"', '"order"', "public.", "shop."];
const USERS = ["id", '"Full Name"', "mood"];

test("tables where a table is expected", async () => {
  for (const sql of ["FROM |", "FROM us|", "FROM shop.orders o, |", "UPDATE |", "x JOIN |"]) {
    assert.deepEqual(await inserted(`SELECT * ${sql}`), TABLES, sql);
  }
  assert.deepEqual(await inserted("DROP TABLE IF EXISTS |"), TABLES);
  assert.deepEqual(await inserted("SELECT * FROM shop.|"), ["orders"]);
  assert.deepEqual(await inserted("SELECT * FROM app.shop.o|"), ["orders"]);
  assert.deepEqual(await inserted("WITH a AS (SELECT 1) SELECT * FROM |"), ["a", ...TABLES]);
});

test("columns of the tables of the statement", async () => {
  assert.deepEqual(await inserted("SELECT | FROM users"), [...USERS, "users."]);
  assert.deepEqual(await inserted("SELECT 1; SELECT u.| FROM users AS u; SELECT 2"), USERS);
  assert.deepEqual(await inserted("SELECT * FROM users; SELECT |"), []);
  assert.deepEqual(await inserted("SELECT * FROM shop.orders WHERE orders.|"), ["id", "total"]);
  assert.deepEqual(await inserted("INSERT INTO shop.orders (id, |"), ["id", "total", "orders."]);
  // In both tables: the name alone would be ambiguous.
  assert.deepEqual(await inserted("SELECT | FROM users u JOIN shop.orders o ON true"), [
    "u.id",
    '"Full Name"',
    "mood",
    "o.id",
    "total",
    "u.",
    "o.",
  ]);
});

test("values of an enum", async () => {
  const values = ["'sad'", "'it''s ok'"];
  assert.deepEqual(await inserted("SELECT * FROM users WHERE mood = |"), values);
  assert.deepEqual(await inserted("SELECT * FROM users u WHERE u.mood NOT IN ('sad', |"), values);
  assert.deepEqual(await accepted("SELECT * FROM users WHERE mood = '|'"), [
    "SELECT * FROM users WHERE mood = 'sad'",
    "SELECT * FROM users WHERE mood = 'it''s ok'",
  ]);
  // The quote just typed pairs with the next one: what is between them stays.
  assert.equal(
    (await accepted("SELECT * FROM users WHERE mood = '| AND id = '1'"))[0],
    "SELECT * FROM users WHERE mood = 'sad' AND id = '1'",
  );
  assert.deepEqual(enumValues("Nullable(Enum8('a\\'b' = 1, 'c' = 2))", MYSQL), ["a'b", "c"]);
  assert.deepEqual(enumValues("varchar(3)", MYSQL), []);
});

test("quotes are those of the database", async () => {
  assert.equal((await accepted('SELECT "Fu|" FROM users'))[1], 'SELECT "Full Name" FROM users');
  const mysql = { ...catalog, syntax: MYSQL };
  assert.equal((await inserted("SELECT * FROM |", mysql))[1], "`Active Users`");
});

test("nothing in comments and texts", async () => {
  for (const sql of ["SELECT 1 -- |", "/* FROM |", "SELECT 'FROM |", "SELECT 1.|"]) {
    assert.deepEqual((await complete(sql.replace("|", ""), sql.indexOf("|"), catalog)).items, []);
  }
  // A comment above changes nothing, nor does an apostrophe in it.
  assert.deepEqual(await inserted("-- it's\nSELECT * FROM users WHERE mood = '|"), [
    "'sad'",
    "'it''s ok'",
  ]);
});

test("keywords follow the case of what is typed", async () => {
  const labels = async (sql: string): Promise<string[]> =>
    (
      await complete(sql, sql.length, {
        ...catalog,
        location: [],
        children: () => Promise.resolve([]),
      })
    ).items.map(({ label }) => label);
  assert.ok((await labels("sel")).includes("select"));
  assert.ok((await labels("S")).includes("SELECT"));
});
