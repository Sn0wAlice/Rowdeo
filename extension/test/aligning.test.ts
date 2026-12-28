import assert from "node:assert/strict";
import { test } from "node:test";
import type { Aligned, StructureDifference } from "../src/messages.ts";
import { chosenFirst, found, inOrder, notesOf, scriptOf, verbOf } from "../webview/aligning.ts";

const difference = (own: Partial<StructureDifference>): StructureDifference => ({
  what: "column",
  name: "a",
  source: "int",
  target: "text",
  reason: null,
  ...own,
});
const aligned = (own: Partial<Aligned>): Aligned => ({
  draft: { columns: [], parts: [] },
  statements: [],
  notes: [],
  lost: [],
  allOrNothing: true,
  leftOut: [],
  refers: [],
  ...own,
});

test("nothing is removed unless the user says so", () => {
  const all = [
    difference({}),
    difference({ target: null }),
    difference({ source: null }),
    difference({ reason: "Computed." }),
  ];
  assert.deepEqual(chosenFirst(all), [0, 1]);
  assert.deepEqual(all.slice(0, 3).map(verbOf), ["Change", "Add", "Remove"]);
});

test("says what was found", () => {
  const table = { name: "t", missing: false, differences: [difference({})], reason: null };
  const missing = { ...table, missing: true, differences: [] };
  const unread = { ...table, differences: [], reason: "No." };
  assert.equal(
    found([table, table, missing, unread], ["x"]),
    "2 tables differ, 1 missing, 1 only there, 1 not compared",
  );
  assert.equal(found([], []), "No difference found");
});

test("a new table comes after those that it refers to", () => {
  const table = (name: string, ...refers: string[]) => ({
    path: ["d", name],
    refers: refers.map((other) => ["d", other]),
  });
  const names = (tables: { path: string[] }[]): string =>
    inOrder(tables as ReturnType<typeof table>[])
      .map(({ path }) => path[1])
      .join("");
  assert.equal(names([table("a", "b"), table("b", "c", "z"), table("c")]), "cba");
  assert.equal(names([table("a", "a")]), "a");
  assert.equal(names([table("a", "b"), table("b", "a")]).length, 2);
  const long = Array.from({ length: 5000 }, (_, at) => table(String(at), String(at + 1)));
  assert.equal(inOrder(long)[0]?.path[1], "4999");
});

test("says what must be made before", () => {
  const made = aligned({ refers: [["d", "x"]], leftOut: ["ENGINE"], notes: ["Note."] });
  assert.deepEqual(notesOf(made, [["d", "x"]]), [
    "It refers to “x”, which is not there yet: make it first.",
    "Not in this SQL: ENGINE",
    "Note.",
  ]);
  assert.equal(notesOf(made, []).length, 2);
});

test("no name or message leaves its comment", () => {
  const breaks = ["\n", "\r", "\r\n", "\v", "\f", "\u0085", "\u2028", "\u2029"];
  for (const line of breaks) {
    const bad = `x${line}DROP TABLE t`;
    const made = aligned({ statements: ["SELECT 1"], notes: [bad], lost: [bad], leftOut: [bad] });
    const pieces = [
      { name: bad, made },
      { name: bad, made: bad },
    ];
    for (const language of ["sql", "mongodb"] as const) {
      const mark = language === "sql" ? "-- " : "// ";
      const lines = scriptOf(bad, pieces, language).split(/[\r\n\v\f\u0085\u2028\u2029]/u);
      const code = lines.filter((text) => text !== "" && !text.startsWith(mark));
      assert.deepEqual(code, [language === "sql" ? "SELECT 1;" : "SELECT 1"]);
    }
  }
});
