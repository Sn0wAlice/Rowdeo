import type { FromPlan, Plan, PlanStep, ToPlan } from "../src/messages.ts";
import {
  heaviest,
  howMade,
  linesOf,
  move,
  notes,
  rowsText,
  shareText,
  timeText,
  title,
  type Line,
} from "./planning.ts";
import { find, icon, showFacts, showMessage } from "./ui.ts";

declare function acquireVsCodeApi(): { postMessage(message: FromPlan): void };
const vscode = acquireVsCodeApi();

document.body.innerHTML = `
<header>
  <div class="status" role="status"></div>
  <button type="button" class="stop secondary" hidden>Cancel</button>
  <button type="button" class="measure secondary" hidden>Run and Measure…</button>
</header>
<main>
  <div class="message" hidden></div>
  <p class="summary" hidden></p>
  <div class="scroll" hidden>
    <table role="treegrid" aria-label="Steps of the plan">
      <thead><tr></tr></thead>
      <tbody></tbody>
    </table>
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
const body = find("tbody");

interface Cell {
  name: string;
  /** Nothing to say in a plan where every step is empty. */
  text: (step: PlanStep) => string;
}
const SHARES = { cost: "Share of cost", time: "Share of time" };
const COLUMNS: Cell[] = [
  { name: "Time", text: ({ time }) => timeText(time) },
  { name: "Rows", text: ({ rows }) => rowsText(rows) },
  { name: "Estimated rows", text: ({ estimated }) => rowsText(estimated) },
  { name: "Runs", text: ({ loops }) => rowsText(loops) },
];

let job: Extract<ToPlan, { type: "explaining" }> | undefined;
let plan: Plan | undefined;
let columns: Cell[] = [];
let lines: Line[] = [];
let selected = "";
const closed = new Set<string>();

function element(name: string, text = "", className = ""): HTMLElement {
  const made = document.createElement(name);
  made.textContent = text;
  made.className = className;
  return made;
}

function shareCell(step: PlanStep): HTMLElement {
  const cell = element("td", "", "share");
  const bar = element("span", "", step.heaviest ? "bar most" : "bar");
  const fill = element("span");
  fill.style.width = `${String((step.share ?? 0) * 100)}%`;
  bar.append(fill);
  cell.append(element("span", shareText(step.share), "percent"), bar);
  return cell;
}

function rowOf({ step, path, level, position, siblings }: Line): HTMLElement {
  const row = document.createElement("tr");
  row.dataset["path"] = path;
  row.ariaLevel = String(level);
  row.ariaPosInSet = String(position);
  row.ariaSetSize = String(siblings);
  if (step.steps.length > 0) {
    row.ariaExpanded = String(!closed.has(path));
  }
  const cell = document.createElement("td");
  const name = element("div", "", "step");
  cell.append(name);
  // Beyond these levels, the names need the room more than the tree does.
  name.style.paddingLeft = `${String(Math.min(level - 1, 12) * 14)}px`;
  const twist = element("span", "", "twist");
  if (step.steps.length > 0) {
    twist.innerHTML = icon("chevron");
  }
  const words = element("div");
  const main = element("div", step.name);
  if (step.target !== null) {
    main.append(" ", element("span", step.target, "target"));
  }
  words.append(main);
  const said = notes(step, plan?.weight ?? null);
  if (said.length > 0) {
    words.append(element("div", said.join(" · "), "note"));
  }
  name.append(twist, words);
  row.append(cell);
  if (plan?.weight) {
    row.append(shareCell(step));
  }
  row.append(...columns.map(({ text }) => element("td", text(step), "number")));
  return row;
}

function draw(): void {
  lines = linesOf(plan?.steps ?? [], closed);
  body.replaceChildren(...lines.map(rowOf));
}

function select(path: string, focus: boolean): void {
  selected = path;
  for (const row of body.querySelectorAll("tr")) {
    const current = row.dataset["path"] === path;
    row.ariaSelected = String(current);
    row.tabIndex = current ? 0 : -1;
    if (current && focus) {
      row.focus({ preventScroll: true });
      row.scrollIntoView({ block: "nearest" });
    }
  }
  const step = lines.find((line) => line.path === path)?.step;
  find(".details").hidden = !step;
  if (step) {
    find(".details h2").textContent = title(step);
    // The server counts it its own way, often with the steps below.
    const cost: [string, string][] =
      step.cost === null ? [] : [["Cost, as the server gives it", String(step.cost)]];
    const facts = [...cost, ...step.facts].flatMap(([name, text]) => [
      element("dt", name),
      element("dd", text),
    ]);
    find("dl").replaceChildren(
      ...(facts.length > 0 ? facts : [element("dd", "The server says nothing more.")]),
    );
  }
}

function toggle(path: string): void {
  if (!closed.delete(path)) {
    closed.add(path);
  }
  draw();
  select(path, true);
}

body.addEventListener("click", (event) => {
  const target = event.target as Element;
  const path = target.closest("tr")?.dataset["path"];
  if (path === undefined) {
    return;
  }
  if (target.closest(".twist")?.hasChildNodes()) {
    toggle(path);
  } else {
    select(path, true);
  }
});
body.addEventListener("keydown", (event) => {
  if (event.ctrlKey || event.metaKey || event.altKey) {
    return;
  }
  const at = lines.findIndex(({ path }) => path === selected);
  const { to, toggle: toggles } = move(event.key, lines, at, closed);
  if (toggles) {
    event.preventDefault();
    toggle(selected);
  } else if (to !== undefined) {
    event.preventDefault();
    select(lines[to]?.path ?? selected, true);
  }
});
find(".stop").addEventListener("click", () => {
  vscode.postMessage({ type: "cancel" });
});
measure.addEventListener("click", () => {
  vscode.postMessage({ type: "measure" });
});

function showPlan(shown: Plan): void {
  plan = shown;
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
  const every = linesOf(steps, new Set());
  columns = COLUMNS.filter(({ name, text }) =>
    name === "Runs"
      ? every.some(({ step }) => step.loops !== null && step.loops !== 1)
      : every.some(({ step }) => text(step) !== ""),
  );
  const names = ["Step", ...(weight ? [SHARES[weight]] : []), ...columns.map(({ name }) => name)];
  find("thead tr").replaceChildren(
    ...names.map((name, index) => {
      const head = element(
        "th",
        name,
        index > 0 && name !== SHARES[weight ?? "cost"] ? "number" : "",
      );
      head.setAttribute("scope", "col");
      return head;
    }),
  );
  const first = heaviest(steps);
  summary.textContent = !first
    ? `${product} gives no cost here, so Rowdeo cannot say which step weighs the most.`
    : weight === "time"
      ? `${title(first.step)} takes the most time: ${timeText(first.step.time)}, ${shareText(first.step.share)} of all the steps.`
      : `${title(first.step)} costs the most: ${shareText(first.step.share)} of the estimated cost.`;
  summary.hidden = false;
  find(".scroll").hidden = false;
  draw();
  select(first?.path ?? "0/", true);
}

window.addEventListener("message", ({ data }: MessageEvent<ToPlan>) => {
  const busy = data.type === "explaining";
  find(".stop").hidden = !busy;
  measure.hidden = !(data.type === "plan" && data.canMeasure);
  switch (data.type) {
    case "explaining":
      job = data;
      plan = undefined;
      closed.clear();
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
