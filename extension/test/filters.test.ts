import assert from "node:assert/strict";
import { test } from "node:test";
import { SavedFilters } from "../src/filters.ts";
import type { FilterColumn } from "../src/messages.ts";
import { choicesOf, testOf, Where, type Choice } from "../webview/where.ts";

const answer = (choice: Choice, first = "", second = "") => ({ choice, first, second });
const condition = (sql: string) => ({ answer: answer("equal", sql), sql });

test("offers what the column can be filtered by", () => {
  const offered = (column: Partial<FilterColumn>, days = true): string =>
    choicesOf({ name: "c", measure: "value", equals: true, contains: true, ...column }, days)
      .map(({ choice }) => choice)
      .join(" ");
  assert.equal(offered({}), "equal different contains null filled");
  assert.equal(offered({ measure: "number" }), "equal different between null filled");
  assert.equal(offered({ measure: "number", equals: false }), "between null filled");
  assert.equal(offered({ measure: "other", equals: false, contains: false }), "null filled");
  const time = { measure: "time", equals: false } as const;
  assert.equal(offered(time), "today yesterday week month year dates null filled");
  assert.equal(offered(time, false), "dates null filled");
});

test("counts whole days", () => {
  assert.deepEqual(testOf(answer("yesterday")), { type: "days", from: -1, before: 0 });
  assert.deepEqual(testOf(answer("week")), { type: "days", from: -6, before: 1 });
  assert.deepEqual(testOf(answer("dates", "2024-02-01", "2024-02-29")), {
    type: "period",
    from: "2024-02-01",
    before: "2024-03-01",
  });
  assert.deepEqual(testOf(answer("dates", "", "2023-12-31")), {
    type: "period",
    from: null,
    before: "2024-01-01",
  });
  assert.deepEqual(testOf(answer("between", "1")), { type: "between", from: "1", to: null });
});

test("keeps what the user wrote", () => {
  const where = new Where();
  assert.equal(where.with("a = 1 OR b = 2", "c", condition("C")), "(a = 1 OR b = 2) AND C");
  let text = where.with(where.text, "d", condition("D"));
  assert.equal(text, "(a = 1 OR b = 2) AND C AND D");
  text = where.with(text, "c", condition("C2"));
  assert.equal(text, "(a = 1 OR b = 2) AND C2 AND D");
  assert.deepEqual(where.columns(text), ["c", "d"]);
  assert.equal(where.answer(text, "c")?.first, "C2");
  // Changed by hand, it is no longer known column by column.
  text += " OR e";
  assert.deepEqual(where.columns(text), []);
  assert.equal(where.answer(text, "c"), undefined);
  text = where.with(text, "c", condition("C"));
  assert.equal(text, "((a = 1 OR b = 2) AND C2 AND D OR e) AND C");
  assert.equal(where.with(text, "c", undefined), "(a = 1 OR b = 2) AND C2 AND D OR e");
  assert.equal(where.with(" ", "c", condition("C")), "C");
  assert.equal(where.with("C", "c", undefined), " ");
});

test("joins the objects of MongoDB", () => {
  const where = new Where();
  where.language = "mongodb";
  assert.equal(where.with("", "a", condition("{ a: 1 }")), "{ a: 1 }");
  assert.equal(
    where.with("{ a: 1 }", "b", condition("{ b: 2 }")),
    "{ $and: [{ a: 1 }, { b: 2 }] }",
  );
  assert.equal(where.with(where.text, "a", undefined), "{ b: 2 }");
  // What the user wrote is one of the conditions, whatever it holds.
  const own = "{ $or: [{ a: 1 }, { b: 1 }] }";
  const text = where.with(own, "a", condition("{ a: 3 }"));
  assert.equal(text, `{ $and: [${own}, { a: 3 }] }`);
  assert.equal(where.with(text, "a", undefined), own);
});

test("keeps the filters of each table apart", async () => {
  const stored = new Map<string, unknown>();
  const filters = new SavedFilters({
    get: (key, otherwise) => (stored.get(key) as typeof otherwise | undefined) ?? otherwise,
    update(key, value) {
      if (value === undefined) {
        stored.delete(key);
      } else {
        stored.set(key, value);
      }
      return Promise.resolve();
    },
  });
  const names = (path: string[]) => filters.list("1", path).map(({ name }) => name);
  await filters.save("1", ["a", "b"], { name: "two", filter: "b = 2" });
  await filters.save("1", ["a", "b"], { name: "one", filter: "b = 1" });
  await filters.save("1", ["a.b"], { name: "other", filter: "c" });
  await filters.save("1", ["a", "b"], { name: "two", filter: "b = 3" });
  assert.deepEqual(names(["a", "b"]), ["one", "two"]);
  assert.equal(filters.list("1", ["a", "b"])[1]?.filter, "b = 3");
  assert.deepEqual(names(["a.b"]), ["other"]);
  assert.deepEqual(filters.list("2", ["a", "b"]), []);
  for (const [path, name] of [
    [["a", "b"], "one"],
    [["a", "b"], "two"],
    [["a.b"], "other"],
  ] as const) {
    await filters.remove("1", path, name);
  }
  assert.equal(stored.size, 0);
});
