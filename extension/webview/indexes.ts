// What the indexes of a schema say of themselves, with the SQL to change them. Nothing runs here:
// the form of the table does, once reviewed.

import type { FromIndexes, IndexFinding, ToIndexes } from "../src/messages.ts";
import { found, indexCount, listed, LISTS, nameOf, proof, worth, type List } from "./indexing.ts";
import { find, showFacts, showMessage } from "./ui.ts";

declare function acquireVsCodeApi(): { postMessage(message: FromIndexes): void };
const vscode = acquireVsCodeApi();

type Checked = Extract<ToIndexes, { type: "checked" }>;

document.body.innerHTML = `
<header>
  <div class="status" role="status"></div>
  <button type="button" class="again secondary">Check Again</button>
</header>
<main>
  <div class="message" role="alert" hidden></div>
  <div class="lists"></div>
</main>`;

const again = find<HTMLButtonElement>(".again");
const lists = find(".lists");
const message = find("main > .message");
/** Where the SQL of each finding goes, by its place. */
const boxes = new Map<number, HTMLElement>();
let shown: Checked | undefined;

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

function row(at: number, finding: IndexFinding, { checked, path }: Checked): HTMLElement {
  const item = element("li");
  const details = element("details");
  const summary = element("summary");
  const table = finding.path.slice(path.length).join(".");
  const words = element("span", "", "words");
  words.append(
    element("b", nameOf(finding)),
    element("span", ` on ${table}`),
    element("span", proof(finding, checked.counters), "proof"),
  );
  summary.append(words);
  const box = element("div", "", "sql");
  box.setAttribute("aria-live", "polite");
  boxes.set(at, box);
  details.append(summary, box);
  details.addEventListener("toggle", () => {
    if (details.open && box.childElementCount === 0) {
      const wait = element("div");
      showMessage(wait, "busy", "Writing the SQL…");
      box.replaceChildren(wait);
      vscode.postMessage({ type: "sql", finding: at });
    }
  });
  item.append(details);
  return item;
}

function section(list: List, data: Checked): HTMLElement {
  const { title, hint, none } = LISTS[list];
  const { counters, findings, uncounted } = data.checked;
  const box = element("section");
  const rows = listed(findings, list);
  box.append(element("h2", `${title} (${String(rows.length)})`));
  if (list === "unused" && counters.type === "unknown") {
    box.firstElementChild?.replaceChildren(title);
    const unknown = element("div");
    showMessage(unknown, "warning", `Rowdeo cannot tell.\n${counters.reason}`);
    box.append(unknown);
    return box;
  }
  box.append(element("p", hint, "hint"));
  if (list === "unused") {
    box.append(element("p", worth(counters, uncounted), "hint"));
  }
  if (rows.length === 0) {
    box.append(element("p", none));
    return box;
  }
  const items = element("ul");
  items.append(...rows.map(([at, finding]) => row(at, finding, data)));
  box.append(items);
  return box;
}

function show(data: Checked): void {
  shown = data;
  const { checked, connection, path } = data;
  const place = [connection, ...path].join(" › ");
  showFacts(find(".status"), found(checked.findings), indexCount(checked.indexes), place);
  boxes.clear();
  const wanted: List[] = checked.keys ? ["repeats", "unused", "key"] : ["repeats", "unused"];
  lists.replaceChildren(...wanted.map((list) => section(list, data)));
}

function showSql({ finding, statements, notes }: Extract<ToIndexes, { type: "sql" }>): void {
  const box = boxes.get(finding);
  if (!box || !shown) {
    return;
  }
  const end = shown.language === "mongodb" ? "" : ";";
  const code = element("pre", statements.map((sql) => `${sql}${end}`).join("\n"));
  code.tabIndex = 0;
  box.replaceChildren(code, ...notes.map((note) => element("p", note, "hint")));
  if (shown.writable) {
    const review = element("button", "Review in the Table Editor…", "secondary");
    review.type = "button";
    review.addEventListener("click", () => {
      vscode.postMessage({ type: "review", finding });
    });
    box.append(review);
  } else {
    box.append(element("p", "This connection is read-only: copy the SQL to use it.", "hint"));
  }
}

again.addEventListener("click", () => {
  vscode.postMessage({ type: "again" });
});

window.addEventListener("message", ({ data }: MessageEvent<ToIndexes>) => {
  switch (data.type) {
    case "sql":
      showSql(data);
      return;
    case "noSql": {
      const error = element("div");
      showMessage(error, "error", data.message);
      boxes.get(data.finding)?.replaceChildren(error);
      return;
    }
    case "checking":
      showMessage(message, "busy", "Reading the indexes…");
      break;
    case "checked":
      showMessage(message, "ok", "");
      show(data);
      break;
    case "failed":
      showMessage(message, "error", data.message);
      break;
  }
  again.disabled = data.type === "checking";
  lists.inert = data.type === "checking";
});

vscode.postMessage({ type: "ready" });
