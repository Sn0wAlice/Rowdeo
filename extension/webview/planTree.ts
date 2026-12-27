// The steps of a plan as a table that opens and closes, for the page of one plan and the one that
// compares two.

import type { Plan, PlanStep } from "../src/messages.ts";
import { linesOf, move, notes, rowsText, shareText, timeText, type Line } from "./planning.ts";
import { icon } from "./ui.ts";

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

export function element(name: string, text = "", className = ""): HTMLElement {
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

/** What the server says of a step, and that has no column. */
export function factsOf(step: PlanStep): HTMLElement[] {
  // The server counts it its own way, often with the steps below.
  const cost: [string, string][] =
    step.cost === null ? [] : [["Cost, as the server gives it", String(step.cost)]];
  const facts = [...cost, ...step.facts].flatMap(([name, text]) => [
    element("dt", name),
    element("dd", text),
  ]);
  return facts.length > 0 ? facts : [element("dd", "The server says nothing more.")];
}

export interface PlanTree {
  /** `marks`: what else to say of a step, by path. */
  show(plan: Plan, marks?: ReadonlyMap<string, string>): void;
  /** Opens what hides the step. With `undefined`, no step is selected. */
  select(path: string | undefined, focus: boolean): void;
}

/** Fills `table`, which is empty. `selected` hears about each choice of the user, not of `select`. */
export function planTree(
  table: HTMLElement,
  selected: (step: PlanStep, path: string) => void,
): PlanTree {
  const head = document.createElement("tr");
  const body = document.createElement("tbody");
  const top = document.createElement("thead");
  top.append(head);
  table.append(top, body);
  let plan: Plan | undefined;
  let marks: ReadonlyMap<string, string> = new Map();
  let columns: Cell[] = [];
  let lines: Line[] = [];
  let current = "";
  const closed = new Set<string>();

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
    const said = [marks.get(path), ...notes(step, plan?.weight ?? null)].filter(Boolean);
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

  function mark(path: string, focus: boolean): void {
    current = path;
    const at = lines.findIndex((line) => line.path === path);
    for (const [index, row] of body.querySelectorAll("tr").entries()) {
      row.ariaSelected = String(index === at);
      // The keyboard must be able to come in.
      row.tabIndex = index === Math.max(at, 0) ? 0 : -1;
      if (index === at) {
        if (focus) {
          row.focus({ preventScroll: true });
        }
        row.scrollIntoView({ block: "nearest" });
      }
    }
  }

  function choose(path: string): void {
    mark(path, true);
    const line = lines.find((line) => line.path === path);
    if (line) {
      selected(line.step, path);
    }
  }

  function toggle(path: string): void {
    if (!closed.delete(path)) {
      closed.add(path);
    }
    draw();
    choose(path);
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
      choose(path);
    }
  });
  body.addEventListener("keydown", (event) => {
    if (event.ctrlKey || event.metaKey || event.altKey) {
      return;
    }
    // Where the keyboard is, even when no step is selected yet.
    const path = (event.target as Element).closest("tr")?.dataset["path"] ?? current;
    const at = lines.findIndex((line) => line.path === path);
    const { to, toggle: toggles } = move(event.key, lines, at, closed);
    if (toggles) {
      event.preventDefault();
      toggle(path);
    } else if (to !== undefined) {
      event.preventDefault();
      choose(lines[to]?.path ?? path);
    }
  });

  return {
    show(shown, said = new Map()) {
      plan = shown;
      marks = said;
      closed.clear();
      const every = linesOf(shown.steps, new Set());
      columns = COLUMNS.filter(({ name, text }) =>
        name === "Runs"
          ? every.some(({ step }) => step.loops !== null && step.loops !== 1)
          : every.some(({ step }) => text(step) !== ""),
      );
      const names = [
        "Step",
        ...(shown.weight ? [SHARES[shown.weight]] : []),
        ...columns.map(({ name }) => name),
      ];
      head.replaceChildren(
        ...names.map((name, index) => {
          const cell = element(
            "th",
            name,
            index > 0 && name !== SHARES[shown.weight ?? "cost"] ? "number" : "",
          );
          cell.setAttribute("scope", "col");
          return cell;
        }),
      );
      draw();
      mark("", false);
    },
    select(path, focus) {
      const parts = (path ?? "").split("/").slice(0, -1);
      const above = parts.slice(1).map((_, index) => `${parts.slice(0, index + 1).join("/")}/`);
      if (above.filter((path) => closed.delete(path)).length > 0) {
        draw();
      }
      mark(path ?? "", focus);
    },
  };
}
