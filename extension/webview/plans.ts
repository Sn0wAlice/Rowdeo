// Two plans side by side, with what changed between them in words.

import type { FromPlans, PlanPair, PlanStep, ToPlans } from "../src/messages.ts";
import {
  changesOf,
  LEFT_OUT,
  twinOf,
  wholeCost,
  warnings,
  type Change,
  type Side,
} from "./planChanges.ts";
import { howMade, title } from "./planning.ts";
import { element, factsOf, planTree, type PlanTree } from "./planTree.ts";
import { find, showFacts, showMessage } from "./ui.ts";

declare function acquireVsCodeApi(): { postMessage(message: FromPlans): void };
const vscode = acquireVsCodeApi();

const SIDES: readonly Side[] = ["left", "right"];
const NAMES = { left: "Left", right: "Right" };

const half = (side: Side): string => `
<section class="${side}" aria-label="${NAMES[side]} plan">
  <h2>${NAMES[side]}</h2>
  <p class="made"></p>
  <div class="scroll">
    <table role="treegrid" aria-label="Steps of the ${side} plan"></table>
  </div>
  <div class="details" aria-live="polite" hidden>
    <h3></h3>
    <dl></dl>
  </div>
  <details class="raw">
    <summary></summary>
    <pre tabindex="0"></pre>
  </details>
  <details class="sql">
    <summary>Statement</summary>
    <pre tabindex="0"></pre>
  </details>
</section>`;

document.body.innerHTML = `
<header><div class="status" role="status"></div></header>
<main>
  <div class="message" hidden></div>
  <p class="summary" hidden></p>
  <ul class="changes"></ul>
  <p class="left-out"></p>
  <div class="halves">${SIDES.map(half).join("")}</div>
</main>`;

let pair: PlanPair | undefined;
const list = find(".changes");

function showStep(side: Side, step: PlanStep | undefined): void {
  find(`.${side} .details`).hidden = !step;
  if (step) {
    find(`.${side} h3`).textContent = title(step);
    find(`.${side} dl`).replaceChildren(...factsOf(step));
  }
}

function stepAt(side: Side, path: string | undefined): PlanStep | undefined {
  const [first, ...others] = (path ?? "").split("/").slice(0, -1).map(Number);
  let step = first === undefined ? undefined : pair?.[side].plan.steps[first];
  for (const index of others) {
    step = step?.steps[index];
  }
  return step;
}

const other = (side: Side): Side => (side === "left" ? "right" : "left");

/** Marks the step at `path`, and the same one on the other side. */
const treeOf = (side: Side): PlanTree =>
  planTree(find(`.${side} table`), (step, path) => {
    showStep(side, step);
    const twin = pair && twinOf(pair.left.plan, pair.right.plan, side, path);
    trees[other(side)].select(twin, false);
    showStep(other(side), stepAt(other(side), twin));
  });
const trees: Record<Side, PlanTree> = { left: treeOf("left"), right: treeOf("right") };

function changeRow(change: Change): HTMLElement {
  const row = document.createElement("li");
  const button = document.createElement("button");
  button.type = "button";
  button.className = "change";
  button.append(element("b", change.title), element("span", change.says.join(" · ")));
  button.addEventListener("click", () => {
    for (const side of SIDES) {
      const path = change[side] ?? undefined;
      trees[side].select(path, false);
      showStep(side, stepAt(side, path));
    }
  });
  row.append(button);
  return row;
}

function show(shown: PlanPair): void {
  pair = shown;
  const changes = changesOf(shown.left.plan, shown.right.plan);
  const count = changes.length;
  const found =
    count === 0
      ? "No difference that stands out"
      : `${String(count)} ${count === 1 ? "difference" : "differences"}`;
  showFacts(find(".status"), found, shown.product, "The right plan against the left one");
  const [first = "", ...others] = warnings(shown);
  showMessage(find(".message"), "warning", [first, ...others].join("\n"));
  const cost = wholeCost(shown);
  find(".summary").hidden = cost === "";
  find(".summary").textContent = cost;
  list.replaceChildren(...changes.map(changeRow));
  find(".left-out").textContent = LEFT_OUT;
  for (const side of SIDES) {
    const { plan, connection, time, sql } = shown[side];
    find(`.${side} .made`).textContent = [
      howMade(plan),
      connection,
      `at ${time}`,
      ...plan.facts.map(([name, value]) => `${name} ${value}`),
    ].join(" · ");
    const marks = new Map(
      changes.flatMap((change) => {
        const path = change[side];
        const only = change[other(side)] === null;
        return path === null ? [] : [[path, only ? "Only here" : "Changed"] as const];
      }),
    );
    trees[side].show(plan, marks);
    find(`.${side} .raw summary`).textContent = `Answer of ${shown.product}`;
    find(`.${side} .raw pre`).textContent = plan.text;
    find(`.${side} .sql pre`).textContent = sql;
  }
}

window.addEventListener("message", ({ data }: MessageEvent<ToPlans>) => {
  show(data);
});

vscode.postMessage({ type: "ready" });
