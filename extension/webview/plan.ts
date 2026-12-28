import type { FromPlan, Plan, PlanStep, ToPlan } from "../src/messages.ts";
import { heaviest, howMade, shareText, timeText, title } from "./planning.ts";
import { factsOf, planTree } from "./planTree.ts";
import { find, showFacts, showMessage } from "./ui.ts";

declare function acquireVsCodeApi(): { postMessage(message: FromPlan): void };
const vscode = acquireVsCodeApi();

document.body.innerHTML = `
<header>
  <div class="status" role="status"></div>
  <button type="button" class="stop secondary" hidden>Cancel</button>
  <button type="button" class="compare secondary" hidden>Compare With…</button>
  <button type="button" class="measure secondary" hidden>Run and Measure…</button>
</header>
<main>
  <div class="message" hidden></div>
  <p class="summary" hidden></p>
  <div class="scroll" hidden>
    <table role="treegrid" aria-label="Steps of the plan"></table>
  </div>
  <section class="details" aria-live="polite" hidden>
    <h2></h2>
    <dl></dl>
  </section>
  <details class="raw" hidden>
    <summary></summary>
    <pre tabindex="0"></pre>
  </details>
  <details class="sql">
    <summary>Statement</summary>
    <pre tabindex="0"></pre>
  </details>
</main>`;

const message = find(".message");
const summary = find(".summary");
const measure = find<HTMLButtonElement>(".measure");
const compare = find<HTMLButtonElement>(".compare");

let job: Extract<ToPlan, { type: "explaining" }> | undefined;

function showStep(step: PlanStep): void {
  find(".details").hidden = false;
  find(".details h2").textContent = title(step);
  find("dl").replaceChildren(...factsOf(step));
}
const tree = planTree(find("table"), showStep);

find(".stop").addEventListener("click", () => {
  vscode.postMessage({ type: "cancel" });
});
measure.addEventListener("click", () => {
  vscode.postMessage({ type: "measure" });
});
compare.addEventListener("click", () => {
  vscode.postMessage({ type: "compare" });
});

function showPlan(shown: Plan): void {
  const { steps, facts, text, weight } = shown;
  const product = job?.product ?? "The server";
  showFacts(
    find(".status"),
    howMade(shown),
    job?.connection ?? "",
    ...facts.map(([name, value]) => `${name} ${value}`),
  );
  const raw = find<HTMLDetailsElement>(".raw");
  raw.hidden = text === "";
  raw.open = steps.length === 0;
  find(".raw summary").textContent = `Answer of ${product}`;
  find(".raw pre").textContent = text;
  if (steps.length === 0) {
    const all = text === "" ? "" : "\nIts whole answer is below.";
    showMessage(message, "warning", `${product} gave no steps for this statement.${all}`);
    return;
  }
  const first = heaviest(steps);
  summary.textContent = !first
    ? `${product} gives no cost here, so Rowdeo cannot say which step weighs the most.`
    : weight === "time"
      ? `${title(first.step)} takes the most time: ${timeText(first.step.time)}, ${shareText(first.step.share)} of all the steps.`
      : `${title(first.step)} costs the most: ${shareText(first.step.share)} of the estimated cost.`;
  summary.hidden = false;
  find(".scroll").hidden = false;
  tree.show(shown);
  tree.select(first?.path ?? "0/", true);
  const step = first?.step ?? steps[0];
  if (step) {
    showStep(step);
  }
}

window.addEventListener("message", ({ data }: MessageEvent<ToPlan>) => {
  if (data.type === "others") {
    compare.disabled = !data.some;
    compare.title = data.some ? "" : `Open another plan of ${data.product} first`;
    return;
  }
  const busy = data.type === "explaining";
  find(".stop").hidden = !busy;
  measure.hidden = !(data.type === "plan" && data.canMeasure);
  compare.hidden = !(data.type === "plan" && data.plan.steps.length > 0);
  switch (data.type) {
    case "explaining":
      job = data;
      for (const part of [summary, find(".scroll"), find(".details"), find(".raw")]) {
        part.hidden = true;
      }
      find(".sql pre").textContent = data.sql;
      showFacts(
        find(".status"),
        data.measure ? "Running the statement…" : "Planning…",
        data.connection,
      );
      showMessage(message, "busy", "");
      break;
    case "plan":
      showPlan(data.plan);
      break;
    case "failed":
      showFacts(find(".status"), "Failed", job?.connection ?? "");
      showMessage(message, "error", data.message);
      break;
    case "cancelled":
      showFacts(find(".status"), "Cancelled", job?.connection ?? "");
      showMessage(
        message,
        "warning",
        job?.measure
          ? "Cancelled\nWhat it wrote before may stay: it depends on the database."
          : "Cancelled",
      );
      break;
  }
});

vscode.postMessage({ type: "ready" });
