import assert from "node:assert/strict";
import { test } from "node:test";
import { Edits } from "../webview/edits.ts";

const columns = ["id", "name"].map((name) => ({ name, typeName: "text" }));
const loaded = [
  ["1", "a"],
  ["2", null],
  ["3", "c"],
];
const start = (): Edits => new Edits((index) => loaded[index] ?? []);

test("lists the changes, deletions first", () => {
  const edits = start();
  const id = edits.add([undefined, undefined]);
  edits.set([id], 1, "new");
  edits.set([1], 1, "");
  edits.set([0], 1, "x");
  edits.delete(2);
  edits.delete(0);
  assert.equal(edits.count, 4);
  assert.deepEqual(edits.changes(columns), [
    {
      type: "delete",
      row: [
        ["id", "3"],
        ["name", "c"],
      ],
    },
    // The row as it was read, without the update that came before.
    {
      type: "delete",
      row: [
        ["id", "1"],
        ["name", "a"],
      ],
    },
    {
      type: "update",
      row: [
        ["id", "2"],
        ["name", null],
      ],
      values: [["name", ""]],
    },
    { type: "insert", values: [["name", "new"]] },
  ]);
});

test("a value set back is not a change", () => {
  const edits = start();
  edits.set([0], 1, "x");
  assert.ok(edits.isUpdated(0, 1) && !edits.isUpdated(0, 0));
  edits.set([0], 1, "a");
  edits.delete(1);
  edits.delete(1);
  assert.equal(edits.count, 0);
  assert.deepEqual(edits.changes(columns), []);
});

test("sets several rows in one step", () => {
  const edits = start();
  const id = edits.add(["9", undefined]);
  edits.set([id, 0, 1], 1, "a");
  // The first row already had this value.
  assert.equal(edits.count, 2);
  assert.deepEqual([edits.row(id)[1], edits.row(0)[1], edits.row(1)[1]], ["a", "a", "a"]);
  edits.undo();
  assert.deepEqual([edits.row(id)[1], edits.row(1)[1], edits.count], [undefined, null, 1]);
});

test("undoes and redoes every step", () => {
  const edits = start();
  edits.set([0], 1, "x");
  edits.add(["9", null]);
  edits.delete(-1);
  edits.discard();
  assert.equal(edits.count, 0);
  edits.undo();
  assert.equal(edits.row(0)[1], "x");
  edits.undo();
  assert.deepEqual(edits.row(-1), ["9", null]);
  edits.redo();
  assert.equal(edits.added, 0);
  edits.undo();
  edits.undo();
  edits.undo();
  assert.ok(!edits.canUndo && edits.canRedo);
  assert.deepEqual(edits.row(0), loaded[0]);
});

test("keeps only the new rows that were not written", () => {
  const edits = start();
  for (const id of ["7", "8", "9"]) {
    edits.add([id, null]);
  }
  edits.saved(2);
  assert.ok(!edits.canUndo);
  assert.deepEqual(edits.row(-1), ["9", null]);
  edits.saved();
  assert.equal(edits.count, 0);
});

test("counts what was written before an error, deletions and updates first", () => {
  const some = (): Edits => {
    const edits = start();
    edits.delete(0);
    edits.set([1], 1, "x");
    edits.add(["8", null]);
    edits.add(["9", null]);
    return edits;
  };
  for (const [written, lost, left] of [
    [0, 2, 2],
    [1, 1, 2],
    [2, 0, 2],
    [3, 0, 1],
  ] as const) {
    const edits = some();
    assert.equal(edits.saved(written), lost);
    assert.equal(edits.count, left);
    assert.deepEqual(edits.row(-left), ["9", null]);
  }
});

test("leaves out the fields that a document does not have", () => {
  const edits = new Edits(() => ["1", undefined]);
  edits.set([0], 1, null);
  assert.ok(edits.isUpdated(0, 1));
  assert.deepEqual(edits.changes(columns), [
    { type: "update", row: [["id", "1"]], values: [["name", null]] },
  ]);
});

test("writes several cells in one step, and adds the rows that are missing", () => {
  const edits = start();
  edits.add([undefined, "a"]);
  edits.write(
    new Map([
      [-1, ["7", "a"]],
      [-2, ["8", undefined]],
      [0, ["1", "x"]],
    ]),
  );
  assert.deepEqual(
    [edits.row(-1), edits.row(-2)],
    [
      ["7", "a"],
      ["8", undefined],
    ],
  );
  assert.deepEqual([edits.added, edits.count], [2, 3]);
  edits.undo();
  assert.deepEqual([edits.added, edits.count], [1, 1]);
});

test("puts changes back on the rows that are as they were", () => {
  const edits = start();
  edits.set([edits.add([undefined, undefined])], 1, "new");
  edits.set([1], 1, "b");
  edits.set([2], 1, "z");
  edits.delete(0);
  const changes = edits.changes(columns);
  // The rows moved, and someone else changed the third one.
  const now = [
    ["9", "i"],
    ["2", null],
    ["1", "a"],
    ["3", "other"],
  ];
  const again = new Edits((index) => now[index] ?? []);
  assert.equal(again.restore(changes, columns, now.length), 1);
  assert.deepEqual(
    again.changes(columns),
    changes.filter((change) => change.type !== "update" || change.row[0]?.[1] !== "3"),
  );
  again.undo();
  assert.equal(again.count, 0);
});
