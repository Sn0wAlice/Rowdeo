import assert from "node:assert/strict";
import { test } from "node:test";
import { copyRequest, pastedCells, plainText } from "../webview/copy.ts";
import type { Value } from "../webview/edits.ts";
import { areaOf, isIn, isOneCell, type Selection } from "../webview/selection.ts";

const at = (row: number, column: number): { row: number; column: number } => ({ row, column });

test("a selection covers both corners, or whole rows and columns", () => {
  const selection: Selection = { focus: at(1, 3), anchor: at(4, 2) };
  assert.deepEqual(areaOf(selection, 10, 5), { top: 1, bottom: 4, left: 2, right: 3 });
  assert.deepEqual(areaOf({ ...selection, whole: "rows" }, 10, 5), {
    ...{ top: 1, bottom: 4 },
    ...{ left: 0, right: 4 },
  });
  // The rows that load later are in it too.
  assert.equal(areaOf({ ...selection, whole: "columns" }, 1000, 5)?.bottom, 999);
  assert.deepEqual(areaOf({ ...selection, whole: "all" }, 2, 2), {
    ...{ top: 0, bottom: 1 },
    ...{ left: 0, right: 1 },
  });
  // Fewer rows than before.
  assert.equal(areaOf(selection, 3, 5)?.bottom, 2);
  assert.equal(areaOf(selection, 1, 5), undefined);
  assert.equal(areaOf(undefined, 10, 5), undefined);
  const one = areaOf({ focus: at(1, 1), anchor: at(1, 1) }, 10, 5);
  assert.ok(one && isOneCell(one) && isIn(one, 1, 1) && !isIn(one, 1, 2));
});

const table: Value[][] = [
  ["1", 'a "b"', null],
  ["2", "", "x\ty"],
  ["3", undefined, "z"],
];
const source = {
  columns: ["id", "a", "b"].map((name) => ({ name, typeName: "t" })),
  get: (index: number) => table[index] ?? [],
};
const area = { top: 0, bottom: 1, left: 1, right: 2 };

test("copies one value as it is, and several as spreadsheets do", () => {
  const one = { ...area, bottom: 0, right: 1 };
  assert.deepEqual(plainText(source, one), { text: 'a "b"', rows: [['a "b"']] });
  assert.deepEqual(plainText(source, area), {
    text: '"a ""b"""\t\n\t"x\ty"',
    rows: table.slice(0, 2).map((row) => row.slice(1)),
  });
  assert.equal(plainText(source, area, 5), "size");
});

test("asks for a format only with values that the table really has", () => {
  const keys = {
    columns: source.columns.slice(0, 1),
    get: (index: number) => (index < 1 ? [String(index + 1)] : undefined),
  };
  assert.deepEqual(copyRequest(source, { ...area, bottom: 0 }, keys), {
    type: "copyAs",
    columns: source.columns.slice(1),
    rows: [['a "b"', null]],
    keys: { columns: keys.columns, rows: [["1"]] },
  });
  const partly = copyRequest(source, area, keys);
  assert.ok(partly.type === "copyAs" && partly.keys === null);
  const refused = [
    copyRequest(source, undefined),
    copyRequest(source, { ...area, bottom: 2 }),
    copyRequest(source, area, keys, 5),
  ].map((request) => request.type === "copyRefused" && request.reason);
  assert.deepEqual(refused, ["nothing", "default", "size"]);
});

test("copies null for a field that a document does not have", () => {
  const whole = { top: 2, bottom: 2, left: 0, right: 2 };
  assert.deepEqual(copyRequest(source, whole), { type: "copyRefused", reason: "default" });
  const copied = copyRequest({ ...source, absent: "missing" }, whole);
  assert.deepEqual(copied.type === "copyAs" && copied.rows, [["3", null, "z"]]);
});

test("pastes what spreadsheets and grids copy", () => {
  const paste = (text: string): unknown => pastedCells("", text);
  assert.deepEqual(paste(""), []);
  // One value alone is taken as it is.
  assert.deepEqual(paste('"a"'), [['"a"']]);
  // Excel ends with a line break.
  assert.deepEqual(paste("a\r\n"), [["a"]]);
  assert.deepEqual(paste("a\tb\r\n1\t\r\n"), [
    ["a", "b"],
    ["1", ""],
  ]);
  assert.deepEqual(paste("a\t"), [["a", ""]]);
  assert.deepEqual(paste("a\n\nb"), [["a"], [""], ["b"]]);
  assert.deepEqual(paste('"a ""b"""\t\n\t"x\r\ny"'), [
    ['a "b"', ""],
    ["", "x\ny"],
  ]);
  assert.deepEqual(paste('"a" b\t"c'), [['"a" b', '"c']]);

  const rows = [["a\nb", null, ""]];
  assert.deepEqual(pastedCells(JSON.stringify(rows), "other"), rows);
  // Any page can write this format.
  assert.deepEqual(pastedCells("[[1]]", "other"), [["other"]]);
});
