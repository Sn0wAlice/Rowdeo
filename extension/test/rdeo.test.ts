import assert from "node:assert/strict";
import { test } from "node:test";
import { matchAnswers, parseBlock, parseDocument, type Kept } from "../src/rdeo.ts";

const GOOD = "connection: Shop\nchart: donut\ntitle: By: country\nx: country\n\nselect 1\n\nfrom a";

test("a block has settings, an empty line, then SQL", () => {
  const block = parseBlock(GOOD);
  assert.equal(block.error, null);
  assert.equal(block.connection, "Shop");
  assert.equal(block.chart, "donut");
  assert.equal(block.title, "By: country");
  assert.equal(block.x, "country");
  assert.equal(block.sql, "select 1\n\nfrom a");
  assert.equal(parseBlock(GOOD.replaceAll("\n", "\r\n")).sql, "select 1\n\nfrom a");
});

test("what is wrong in a block is said", () => {
  const error = (text: string): string => parseBlock(text).error ?? "";
  assert.match(error("chart: bars\n\nselect 1"), /does not say which connection/);
  assert.match(error("connection: A\nselect 1"), /not a setting: select 1\nLeave an empty line/);
  assert.match(error("connection: A\ncolour: red\n\nselect 1"), /no setting called "colour"/);
  assert.match(error("connection: A\nchart: cake\n\nselect 1"), /no chart called "cake"/);
  assert.match(error("connection: A\nchart: constructor\n\nselect 1"), /no chart called/);
  assert.match(error("connection: A\nchart: table\nx: a\n\nselect 1"), /"x" does nothing/);
  assert.match(error("connection: A\norder: up\n\nselect 1"), /no order called "up"/);
  assert.match(error("connection: A\nconnection: B\n\nselect 1"), /there twice/);
  assert.match(error("connection: A\nchart: bars"), /no query/);
  assert.match(error(""), /does not say which connection/);
});

test("the key follows the query and the connection, not the drawing", () => {
  const { key } = parseBlock("connection: A\nchart: bars\n\nselect 1");
  assert.equal(parseBlock("connection: A\nchart: pie\ntitle: T\n\nselect 1").key, key);
  assert.notEqual(parseBlock("connection: B\n\nselect 1").key, key);
  assert.notEqual(parseBlock("connection: A\n\nselect 2").key, key);
});

test("blocks are found where Markdown allows code, and only those", () => {
  const { content, blocks } = parseDocument(
    [
      "# Title",
      "```rowdeo\nconnection: A\n\nselect 1\n```",
      "- item\n\n  ```rowdeo\n  connection: B\n\n  select 2\n  ```",
      "```sql\nselect 3\n```",
      "```rowdeosql\nselect 4\n```",
      "<script>alert(1)</script>",
    ].join("\n\n"),
  );
  assert.deepEqual(
    blocks.map(({ connection, sql, error }) => [connection, sql, error]),
    [
      ["A", "select 1", null],
      ["B", "select 2", null],
    ],
  );
  assert.equal(content.filter(({ type }) => type === "rowdeo").length, 1);
  assert.throws(() => parseDocument("a".repeat(1_000_001)), /too long/);
});

const kept = (sql: string, index: number, title = ""): Kept => ({
  ...{ id: sql, connection: "A", at: 0, complete: true, columns: [], rows: [], title, index },
  key: parseBlock(`connection: A\n\n${sql}`).key,
});
const shown = (queries: [string, string?][], answers: Kept[]): (string | undefined)[] =>
  matchAnswers(
    queries.map(([sql, title = ""]) => parseBlock(`connection: A\ntitle: ${title}\n\n${sql}`)),
    answers,
  ).map((answer) => answer?.id);

test("an answer follows its query, then its title, then its place", () => {
  const answers = [kept("q1", 0), kept("q2", 1, "Sales")];
  assert.deepEqual(shown([["q1"], ["q2", "Sales"]], answers), ["q1", "q2"]);
  // A block was added above.
  assert.deepEqual(shown([["new"], ["q1"], ["q2", "Sales"]], answers), [undefined, "q1", "q2"]);
  // Its query was changed: by title wherever it is, by place without one.
  assert.deepEqual(shown([["other", "Sales"], ["q1"]], answers), ["q2", "q1"]);
  assert.deepEqual(shown([["changed"], ["q2", "Sales"]], answers), ["q1", "q2"]);
  // Twice the same query: one answer for both.
  assert.deepEqual(shown([["q1"], ["q1"]], answers), ["q1", "q1"]);
});
