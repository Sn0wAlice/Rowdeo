import assert from "node:assert/strict";
import { test } from "node:test";
import type { Change } from "../src/messages.ts";
import { compared } from "../webview/reviewing.ts";

const update = (id: string, before: string | null, after: string | null): Change => ({
  type: "update",
  row: [
    ["id", id],
    ["name", before],
  ],
  values: [["name", after]],
});

test("shows each value before and after, by row", () => {
  const changes: Change[] = [
    { type: "delete", row: [["id", "1"]] },
    update("2", null, ""),
    { type: "insert", values: [["id", "3"]] },
  ];
  assert.deepEqual(compared(changes, ["id"]), {
    values: [{ row: "id 2", column: "name", before: null, after: "" }],
    more: 0,
  });
});

test("stays short, and says what is left out", () => {
  const { values, more } = compared(
    Array.from({ length: 203 }, (_, id) => update(String(id), "x".repeat(300), "y")),
    ["id"],
  );
  assert.deepEqual([values.length, more, values[0]?.before?.length], [200, 3, 201]);
});
