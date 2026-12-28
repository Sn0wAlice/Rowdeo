import assert from "node:assert/strict";
import { test } from "node:test";
import { question, scriptOf } from "../src/replacing.ts";

test("shows every statement as it runs", () => {
  assert.equal(scriptOf(["BEGIN", "CREATE f;\n", "COMMIT"]), "BEGIN;\n\nCREATE f;\n\nCOMMIT;\n");
});

test("names the routine, where it is and what else changes", () => {
  const routine = {
    kind: "function" as const,
    path: ["shop", "public", "f(integer)"],
    connection: "Production",
  };
  const { message, detail, button } = question(routine, ["Rights are lost."]);
  assert.equal(message, "Replace the function “f(integer)”?");
  assert.ok(detail.startsWith("Connection: Production\nIn: shop › public\n\nRights are lost.\n\n"));
  assert.equal(button, "Replace Function");
});
