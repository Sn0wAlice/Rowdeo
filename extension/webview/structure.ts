// The structure of two schemas, side by side, with the SQL to bring one to the other. Nothing runs
// here: the form of the table does, once reviewed.

import type { FromStructure, StructureDifference, ToStructure, Wanted } from "../src/messages.ts";
import { chosenFirst, count, found, titleOf, verbOf } from "./aligning.ts";
import { find, showFacts, showMessage } from "./ui.ts";

declare function acquireVsCodeApi(): { postMessage(message: FromStructure): void };
const vscode = acquireVsCodeApi();

type Compared = Extract<ToStructure, { type: "compared" }>;
type Unlike = Compared["tables"][number];

document.body.innerHTML = `
<header>
  <div class="status" role="status"></div>
  <button type="button" class="swap secondary">Swap Sides</button>
  <button type="button" class="again secondary">Compare Again</button>
  <button type="button" class="script" disabled>Open as a Script</button>
</header>
<main>
  <div class="message" role="alert" hidden></div>
  <p class="sides" hidden></p>
  <div class="lists"></div>
</main>`;

const again = find<HTMLButtonElement>(".again");
const swap = find<HTMLButtonElement>(".swap");
const script = find<HTMLButtonElement>(".script");
const lists = find(".lists");
const sides = find(".sides");
const message = find("main > .message");

/** What the user chose for a table, and where its SQL goes. */
interface Row {
  chosen: Set<number>;
  /** A new table is made, or not. */
  wanted: boolean;
  details: HTMLDetailsElement;
  box: HTMLElement;
  /** That of the last question. */
  turn: number;
}
const rows = new Map<number, Row>();
let shown: Compared | undefined;

function element<K extends keyof HTMLElementTagNameMap>(
  tag: K,
  text = "",
  className = "",
): HTMLElementTagNameMap[K] {
  const made = document.createElement(tag);
  made.textContent = text;
  made.className = className;
  return made;
}

function checkbox(checked: boolean, change: (checked: boolean) => void): HTMLInputElement {
  const input = element("input");
  input.type = "checkbox";
  input.checked = checked;
  input.addEventListener("change", () => {
    change(input.checked);
    showScript();
  });
  return input;
}

const wantedOf = (table: number, { chosen }: Row): Wanted => ({
  table,
  chosen: [...chosen].sort((a, b) => a - b),
});

/** The tables that the script changes. */
const wanted = (): Wanted[] =>
  [...rows]
    .filter(([at, row]) => (shown?.tables[at]?.missing ? row.wanted : row.chosen.size > 0))
    .map(([at, row]) => wantedOf(at, row));

function showScript(): void {
  script.disabled = wanted().length === 0;
}

/** Asks for the SQL of a table that is open. */
function ask(at: number): void {
  const row = rows.get(at);
  if (!row?.details.open) {
    return;
  }
  row.turn += 1;
  const { missing, differences = [] } = shown?.tables[at] ?? {};
  if (missing === false && row.chosen.size === 0) {
    if (differences.every(({ reason }) => reason !== null)) {
      return;
    }
    row.box.replaceChildren(element("p", "Choose a difference to see its SQL.", "hint"));
    return;
  }
  const wait = element("div");
  showMessage(wait, "busy", "Writing the SQL…");
  row.box.replaceChildren(wait);
  vscode.postMessage({ type: "sql", turn: row.turn, ...wantedOf(at, row) });
}

function side(name: string, text: string | null): HTMLElement {
  const box = element("span", `${name}: `, "side");
  box.append(text === null ? "not there" : element("code", text || "nothing"));
  return box;
}

function differenceRow(at: number, row: Row, place: number, own: StructureDifference): HTMLElement {
  const item = element("li");
  const words = element("label");
  const title = titleOf(own);
  const doing = `${verbOf(own)} ${title.charAt(0).toLowerCase()}${title.slice(1)}`;
  words.append(element("b", own.reason === null ? doing : title));
  if (own.reason === null) {
    const input = checkbox(row.chosen.has(place), (checked) => {
      row.chosen[checked ? "add" : "delete"](place);
      ask(at);
    });
    input.id = `d-${String(at)}-${String(place)}`;
    words.htmlFor = input.id;
    item.append(input);
  }
  words.append(side("Model", own.source), side("To change", own.target));
  if (own.reason !== null) {
    words.append(element("span", `Not written by Rowdeo. ${own.reason}`, "side"));
  }
  item.append(words);
  return item;
}

function tableRow(at: number, table: Unlike): HTMLElement {
  const item = element("li");
  const { name, missing, differences, reason } = table;
  if (reason !== null) {
    const words = element("div", "", "words");
    words.append(element("b", name), element("span", reason, "proof"));
    item.append(words);
    return item;
  }
  const details = element("details");
  const box = element("div", "", "sql");
  box.setAttribute("aria-live", "polite");
  const row: Row = {
    chosen: new Set(chosenFirst(differences)),
    wanted: missing,
    details,
    box,
    turn: 0,
  };
  rows.set(at, row);
  const summary = element("summary");
  summary.append(element("b", name));
  if (!missing) {
    summary.append(
      element("span", ` · ${count(differences.length, "difference", "differences")}`, "hint"),
    );
  }
  details.append(summary);
  if (missing) {
    const label = element("label", "", "keep hint");
    label.append(
      checkbox(true, (checked) => {
        row.wanted = checked;
      }),
      "In the script",
    );
    details.append(label);
  } else {
    const list = element("ul", "", "differences");
    list.append(...differences.map((own, place) => differenceRow(at, row, place, own)));
    details.append(list);
  }
  details.append(box);
  details.addEventListener("toggle", () => {
    if (details.open && box.childElementCount === 0) {
      ask(at);
    }
  });
  item.append(details);
  return item;
}

function section(title: string, hint: string, number: number): HTMLElement {
  const box = element("section");
  box.append(element("h2", `${title} (${number.toLocaleString("en-US")})`));
  if (hint) {
    box.append(element("p", hint, "hint"));
  }
  return box;
}

function show(data: Compared): void {
  shown = data;
  rows.clear();
  const { tables, extra, same } = data;
  const [model, changed] = [data.source, data.target].map((words) => words.join(" › "));
  showFacts(
    find(".status"),
    found(tables, extra),
    count(same, "table is alike", "tables are alike"),
  );
  sides.replaceChildren(
    element("b", model),
    " is the model. ",
    element("b", changed),
    data.writable ? " is the one to change." : " is the one to change, and it is read-only here.",
  );
  sides.hidden = false;
  const all = [...tables.entries()];
  const lists_: [string, string, [number, Unlike][]][] = [
    [
      "Tables that differ",
      "What only the one to change has stays, unless you choose to remove it. The names of keys, checks and indexes do not count, nor does the order of the columns.",
      all.filter(([, { missing, reason }]) => !missing && reason === null),
    ],
    [
      "Missing tables",
      "The one to change does not have them.",
      all.filter(([, { missing, reason }]) => missing && reason === null),
    ],
    [
      "Tables that Rowdeo cannot make",
      "They are missing too.",
      all.filter(([, { missing, reason }]) => missing && reason !== null),
    ],
    [
      "Tables that were not compared",
      "",
      all.filter(([, { missing, reason }]) => !missing && reason !== null),
    ],
  ];
  const sections = lists_
    .filter(([, , some]) => some.length > 0)
    .map(([title, hint, some]) => {
      const box = section(title, hint, some.length);
      const items = element("ul");
      items.append(...some.map(([at, table]) => tableRow(at, table)));
      box.append(items);
      return box;
    });
  if (extra.length > 0) {
    const hint = "The model does not have them. Rowdeo never writes their removal.";
    const box = section("Tables only in the one to change", hint, extra.length);
    box.append(element("p", extra.join(", "), "names"));
    sections.push(box);
  }
  if (sections.length === 0) {
    const what = same === 0 ? "There is no table to compare." : "Their tables are alike.";
    sections.push(element("p", what));
  }
  sections.push(
    element(
      "p",
      "Only tables are compared: their columns, keys, checks and indexes, and what the server says after them. Views, triggers, routines, sequences, comments and rights are not.",
      "hint",
    ),
  );
  lists.replaceChildren(...sections);
}

function showSql(data: Extract<ToStructure, { type: "sql" }>): void {
  const { table, statements, notes, lost } = data;
  const row = rows.get(table);
  if (!row || !shown) {
    return;
  }
  const end = shown.language === "mongodb" ? "" : ";";
  const code = element("pre", statements.map((sql) => `${sql}${end}`).join("\n"));
  code.tabIndex = 0;
  row.box.replaceChildren();
  if (lost.length > 0) {
    const warning = element("div", "", "message");
    showMessage(warning, "warning", ["This cannot be undone.", ...lost].join("\n"));
    row.box.append(warning);
  }
  row.box.append(code, ...notes.map((note) => element("p", note, "hint")));
  if (shown.writable) {
    const review = element("button", "Review in the Table Editor…", "secondary");
    review.type = "button";
    review.addEventListener("click", () => {
      vscode.postMessage({ type: "review", turn: row.turn, ...wantedOf(table, row) });
    });
    row.box.append(review);
  } else {
    const hint = "This connection is read-only: copy the SQL, or open the script, to use it.";
    row.box.append(element("p", hint, "hint"));
  }
}

again.addEventListener("click", () => {
  vscode.postMessage({ type: "again" });
});
swap.addEventListener("click", () => {
  vscode.postMessage({ type: "swap" });
});
script.addEventListener("click", () => {
  script.disabled = true;
  showMessage(message, "busy", "Writing the script…");
  vscode.postMessage({ type: "script", wanted: wanted() });
});

window.addEventListener("message", ({ data }: MessageEvent<ToStructure>) => {
  switch (data.type) {
    case "sql":
    case "noSql": {
      const row = rows.get(data.table);
      // Another choice was made meanwhile.
      if (row?.turn !== data.turn) {
        return;
      }
      if (data.type === "sql") {
        showSql(data);
        return;
      }
      const error = element("div");
      showMessage(error, "error", data.message);
      row.box.replaceChildren(error);
      return;
    }
    case "comparing": {
      const { done, total } = data;
      const far = total === 0 ? "" : ` ${String(done)} of ${count(total, "table", "tables")}`;
      showMessage(message, "busy", `Comparing…${far}`);
      break;
    }
    case "compared":
      showMessage(message, "ok", "");
      show(data);
      break;
    case "failed":
    case "script":
      showMessage(message, data.type === "script" && !data.failed ? "ok" : "error", data.message);
      break;
  }
  const isBusy = data.type === "comparing";
  again.disabled = swap.disabled = isBusy;
  lists.inert = isBusy;
  if (isBusy) {
    script.disabled = true;
  } else {
    showScript();
  }
});

vscode.postMessage({ type: "ready" });
