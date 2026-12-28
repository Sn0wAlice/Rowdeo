import assert from "node:assert/strict";
import { test } from "node:test";
import type { PlanStep } from "../src/messages.ts";
import {
  heaviest,
  howMade,
  linesOf,
  move,
  notes,
  rowsText,
  shareText,
  timeText,
} from "../webview/planning.ts";

const step = (name: string, more: Partial<PlanStep> = {}): PlanStep => ({
  ...{ name, target: null, estimated: null, rows: null, loops: null, cost: null, time: null },
  ...{ share: null, heaviest: false, reads: null, facts: [], steps: [], ...more },
});
const tree = [
  step("sort", { steps: [step("join", { steps: [step("a"), step("b", { heaviest: true })] })] }),
  step("other"),
];
const names = (closed: string[]): string[] =>
  linesOf(tree, new Set(closed)).map(({ step, level }) => `${String(level)} ${step.name}`);

test("a closed step hides those below", () => {
  assert.deepEqual(names([]), ["1 sort", "2 join", "3 a", "3 b", "1 other"]);
  assert.deepEqual(names(["0/0/"]), ["1 sort", "2 join", "1 other"]);
  assert.equal(heaviest(tree)?.path, "0/0/1/");
  assert.equal(heaviest([step("x")]), undefined);
});

test("keys move as in a tree", () => {
  const go = (key: string, at: number, closed: string[] = []): unknown =>
    move(key, linesOf(tree, new Set(closed)), at, new Set(closed));
  assert.deepEqual(go("ArrowDown", 4), { to: 4 });
  assert.deepEqual(go("ArrowUp", 0), { to: 0 });
  assert.deepEqual(go("ArrowRight", 0), { to: 1 });
  assert.deepEqual(go("ArrowRight", 0, ["0/"]), { toggle: true });
  assert.deepEqual(go("ArrowRight", 2), {});
  assert.deepEqual(go("ArrowLeft", 3), { to: 1 });
  assert.deepEqual(go("ArrowLeft", 1), { toggle: true });
  assert.deepEqual(go("ArrowLeft", 4), {});
  assert.deepEqual(go("Enter", 4), {});
  assert.deepEqual(go("End", 0), { to: 4 });
  assert.deepEqual(go("x", 0), {});
  assert.deepEqual(go("ArrowDown", -1), {});
});

test("what stands out is said in words", () => {
  const said = (more: Partial<PlanStep>): string[] => notes(step("s", more), "time");
  assert.deepEqual(said({ heaviest: true }), ["Takes the most time"]);
  assert.deepEqual(notes(step("s", { heaviest: true }), "cost"), ["Costs the most"]);
  assert.deepEqual(said({ estimated: 10, rows: 99 }), []);
  assert.deepEqual(said({ estimated: 10, rows: 2500 }), ["250 times more rows than estimated"]);
  assert.deepEqual(said({ estimated: 500, rows: 0 }), ["500 times fewer rows than estimated"]);
  assert.deepEqual(said({ estimated: 0.01, rows: 1 }), []);
  assert.deepEqual(said({ estimated: 500, rows: 0, loops: 0 }), ["Never ran"]);
});

test("a measure that did not write says so", () => {
  const plan = { weight: null, steps: [], facts: [], text: "" };
  const said = (measured: boolean, writesLeftOut: boolean): string =>
    howMade({ ...plan, measured, writesLeftOut });
  assert.match(said(false, false), /did not run/);
  assert.match(said(true, false), /the statement ran/);
  assert.match(said(true, true), /not done/);
});

test("numbers stay short", () => {
  assert.deepEqual([null, 0, 9.9, 1234567].map(rowsText), ["", "0", "9.9", "1,234,567"]);
  assert.deepEqual([null, 0, 0.0002, 5.4123, 2345].map(timeText), [
    "",
    "0 ms",
    "under 0.001 ms",
    "5.41 ms",
    "2.35 s",
  ]);
  assert.deepEqual([null, 0, 0.004, 0.5049, 1].map(shareText), [
    "",
    "0%",
    "under 1%",
    "50%",
    "100%",
  ]);
});
