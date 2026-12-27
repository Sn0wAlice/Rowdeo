import assert from "node:assert/strict";
import { test } from "node:test";
import type { Statement } from "../src/messages.ts";
import { warningOf } from "../src/warning.ts";
import { effect, progress, stepOf } from "../webview/steps.ts";

const statement = (more: Partial<Statement> = {}): Statement => ({
  line: 1,
  text: "SELECT 1",
  warning: null,
  counts: false,
  ...more,
});
const none = { columns: [], count: 0, affected: null };

test("says what each statement of a script became", () => {
  const script = [statement(), statement({ counts: true }), statement(), statement()];
  const given = [
    { columns: ["id"], count: 1, affected: null },
    { ...none, affected: 1200 },
  ];
  const texts = (state: Parameters<typeof stepOf>[2]): string[] =>
    script.map((one, index) => stepOf(index, 2, state, one, given[index]).text);
  assert.deepEqual(texts("running"), ["1 row", "1,200 rows affected", "Running…", ""]);
  assert.deepEqual(texts("failed"), ["1 row", "1,200 rows affected", "Failed", "Not run"]);
  assert.deepEqual(texts("cancelled"), ["1 row", "1,200 rows affected", "Cancelled", "Not run"]);
  assert.deepEqual(progress(script, given, 2, "failed"), [
    "Failed at 3 of 4",
    "1,200 rows affected",
  ]);
  assert.deepEqual(progress(script, [], 4, "done"), ["4 statements done"]);
});

test("counts 0 rows only where it means something", () => {
  const zero = { ...none, affected: 0 };
  assert.equal(effect(statement({ counts: true }), zero), "0 rows affected");
  assert.equal(effect(statement(), zero), "Done");
  assert.equal(effect(statement({ counts: true }), none), "Done");
});

test("names the statements that touch every row", () => {
  assert.equal(warningOf([statement()], "prod"), undefined);
  const one = warningOf(
    [statement(), statement({ line: 7, text: "DELETE FROM t", warning: "DELETE" })],
    "prod",
  );
  assert.match(one?.message ?? "", /^This DELETE has no WHERE/);
  assert.equal(one?.detail, "Line 7: DELETE FROM t\n\nConnection: prod");
  const many = Array.from({ length: 7 }, () => statement({ text: "x", warning: "UPDATE" }));
  assert.match(warningOf(many, "prod")?.detail ?? "", /And 2 more\./);
  const asked = (...warnings: Statement["warning"][]): string =>
    warningOf(
      warnings.map((warning) => statement({ warning })),
      "prod",
    )?.message ?? "";
  assert.match(asked("deleteMany"), /empty filter: it deletes every document/);
  assert.match(asked("$out"), /replaces a whole collection/);
  assert.match(asked("$out", "updateMany"), /^2 statements write in a whole collection/);
  assert.match(asked("UPDATE", "DELETE"), /^2 statements have no WHERE/);
});
