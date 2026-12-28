import assert from "node:assert/strict";
import { test } from "node:test";
import type { Plan, PlanReads, PlanStep } from "../src/messages.ts";
import { changesOf, twinOf, warnings, wholeCost } from "../webview/planChanges.ts";

const step = (name: string, more: Partial<PlanStep> = {}): PlanStep => ({
  ...{ name, target: null, estimated: null, rows: null, loops: null, cost: null, time: null },
  ...{ share: null, heaviest: false, reads: null, facts: [], steps: [], ...more },
});
const plan = (steps: PlanStep[], more: Partial<Plan> = {}): Plan => ({
  ...{ measured: false, writesLeftOut: false, weight: "cost", steps, facts: [], text: "" },
  ...more,
});
const reads = (table: string, index?: string): Partial<PlanStep> => {
  const type = index === undefined ? "table" : "index";
  const how: PlanReads = { table, how: { type }, index: index ?? null };
  return { target: table, reads: how };
};
const said = (left: Plan, right: Plan): string[] =>
  changesOf(left, right).map(({ title, says }) => `${title}: ${says.join(", ")}`);

test("a table read another way comes first", () => {
  const left = plan([
    step("Sort", { share: 0.7, steps: [step("Index Scan", { ...reads("o", "k"), share: 0.3 })] }),
  ]);
  const right = plan([
    step("Sort", {
      share: 0.1,
      steps: [step("Seq Scan", { ...reads("o"), share: 0.9, estimated: 12000 })],
    }),
  ]);
  assert.deepEqual(said(left, right), [
    "o: Reads the table without an index instead of using the index k, 90% of the cost instead of 30%",
    "Sort: 10% of the cost instead of 70%",
  ]);
  assert.deepEqual(
    said(right, left)[0]?.split(",")[0],
    "o: Uses the index k instead of reading the table without an index",
  );
  assert.deepEqual(changesOf(left, left), []);
  assert.equal(twinOf(left, right, "right", "0/0/"), "0/0/");
});

test("what has no clear twin is on one side only", () => {
  const left = plan([step("Hash Join", { steps: [step("Seq Scan", reads("a"))] })]);
  const right = plan([
    step("Nested Loop", { steps: [step("Seq Scan", reads("a")), step("Seq Scan", reads("a"))] }),
  ]);
  assert.deepEqual(said(left, right), [
    "Hash Join: Only on the left",
    "Seq Scan on a: Only on the left",
    "Nested Loop: Only on the right",
    "Seq Scan on a: Only on the right",
    "Seq Scan on a: Only on the right",
  ]);
  assert.equal(twinOf(left, right, "left", "0/0/"), undefined);
});

test("an alias tells two readings of a table apart", () => {
  const at = (alias: string, index?: string): PlanStep =>
    step("Scan", { ...reads("t", index), target: `t ${alias}` });
  const left = plan([at("a", "k"), at("b")]);
  const right = plan([at("b"), at("a")]);
  assert.deepEqual(
    changesOf(left, right).map(({ left, right }) => [left, right]),
    [["0/", "1/"]],
  );
});

test("a step at the same place is the same one", () => {
  const left = plan([step("Sort", { steps: [step("Join")] })]);
  const right = plan([step("Sort", { steps: [step("Sort", { steps: [step("Join")] })] })]);
  assert.deepEqual(
    changesOf(left, right).map(({ left, right }) => [left, right]),
    [[null, "0/0/"]],
  );
});

test("numbers are told when they are far apart", () => {
  const one = (more: Partial<PlanStep>, measured = true): Plan =>
    plan([step("s", more)], { measured, weight: measured ? "time" : "cost" });
  assert.deepEqual(said(one({ estimated: 10 }), one({ estimated: 19 })), []);
  assert.deepEqual(said(one({ estimated: 0 }), one({ estimated: 1 })), []);
  assert.deepEqual(said(one({ estimated: 40 }), one({ estimated: 12000 })), [
    "s: Estimated at 12,000 rows instead of 40",
  ]);
  assert.deepEqual(said(one({ time: 0.1 }), one({ time: 0.9 })), []);
  assert.deepEqual(said(one({ time: 900, rows: 5 }), one({ time: 3, rows: 5 })), [
    "s: Took 3 ms instead of 900 ms",
  ]);
  assert.deepEqual(said(one({ loops: 1, rows: 9 }), one({ loops: 0, rows: 0 })), [
    "s: Never ran, but did on the left",
  ]);
  // An estimate has no times, and its shares are of something else.
  assert.deepEqual(said(one({ share: 0.1 }, false), one({ share: 0.9, time: 5, rows: 9 })), []);
});

test("what a server left out is compared as it says it", () => {
  const part = (of: string): Plan =>
    plan([step("Read", { reads: { table: "t", how: { type: "part", of }, index: null } })]);
  assert.deepEqual(said(part("69 of 85 granules"), part("2 of 85 granules")), [
    "t: Reads 2 of 85 granules instead of 69 of 85 granules",
  ]);
});

test("says what makes two plans hard to compare", () => {
  const tab = (sql: string, measured: boolean) => ({
    ...{ connection: "c", time: "", sql },
    plan: plan([], { measured }),
  });
  const same = { product: "P", sameConnection: true, sameValues: true };
  const pair = { ...same, left: tab("a", false), right: tab("a", false) };
  assert.deepEqual(warnings(pair), []);
  assert.match(warnings({ ...pair, sameValues: false }).join(), /other parameters/);
  assert.match(warnings({ ...pair, right: tab("b", false) }).join(), /statements/);
  assert.match(warnings({ ...pair, sameConnection: false }).join(), /two connections/);
  const costs = (cost: number) => ({ ...tab("a", false), plan: plan([step("s", { cost })]) });
  const priced = { ...pair, left: costs(90.5), right: costs(8.3) };
  assert.equal(wholeCost(priced), "P estimates the whole cost at 8.3 instead of 90.5.");
  assert.equal(wholeCost({ ...priced, sameConnection: false }), "");
  assert.equal(wholeCost(pair), "");
  assert.match(warnings({ ...pair, right: tab("a", true) }).join(), /^The right plan is measured/);
});
