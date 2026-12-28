// What Flyway, Prisma and Rails did in a schema, next to the files of the project. It only shows.

import type { FromMigrations, Migration, MigrationHistory, ToMigrations } from "../src/messages.ts";
import {
  compared,
  dateOf,
  grouped,
  GROUPS,
  nameOf,
  says,
  summary,
  TOOLS,
  type Group,
} from "./migrating.ts";
import { find, showFacts, showMessage } from "./ui.ts";

declare function acquireVsCodeApi(): { postMessage(message: FromMigrations): void };
const vscode = acquireVsCodeApi();

type Read = Extract<ToMigrations, { type: "read" }>;

document.body.innerHTML = `
<header>
  <div class="status" role="status"></div>
  <button type="button" class="again secondary">Read Again</button>
</header>
<main>
  <div class="message" role="alert" hidden></div>
  <div class="lists"></div>
</main>`;

const again = find<HTMLButtonElement>(".again");
const lists = find(".lists");
const message = find("main > .message");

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

function button(text: string, className: string, answer: FromMigrations): HTMLButtonElement {
  const made = element("button", text, className);
  made.type = "button";
  made.addEventListener("click", () => {
    vscode.postMessage(answer);
  });
  return made;
}

function row(history: number, at: number, migration: Migration): HTMLElement {
  const item = element("li");
  const name = nameOf(migration);
  item.append(
    migration.file === null
      ? element("b", name)
      : button(name, "link", { type: "open", history, migration: at }),
  );
  const facts = [dateOf(migration.at), says(migration)].filter((fact) => fact !== "");
  if (facts.length > 0) {
    item.append(element("span", facts.join(" · "), "proof"));
  }
  if (migration.log !== null) {
    const log = element("pre", migration.log);
    log.tabIndex = 0;
    item.append(log);
  }
  return item;
}

function section(at: number, history: MigrationHistory, data: Read): HTMLElement {
  const { tool, table, migrations, error } = history;
  const box = element("section");
  box.append(element("h2", `${TOOLS[tool].name}: ${table}`));
  const facts = element("p");
  showFacts(facts, ...(summary(history) as [string, ...string[]]));
  const { text, warning } = compared(history, data.folders[table], data.several[table] ?? 0);
  const place = element("div", "", "place");
  const words = element("div", text);
  if (error !== null) {
    showMessage(words, "error", error);
  } else if (warning) {
    showMessage(words, "warning", text);
  }
  const label = data.folders[table] ? "Change Folder…" : "Choose Folder…";
  place.append(words, button(label, "secondary", { type: "choose", history: at }));
  box.append(facts, place);
  for (const group of Object.keys(GROUPS) as Group[]) {
    const rows = grouped(migrations, group);
    if (rows.length === 0) {
      continue;
    }
    const { title, open } = GROUPS[group];
    const details = element("details");
    details.open = open;
    details.append(element("summary", `${title} (${rows.length.toLocaleString("en-US")})`));
    const items = element("ul");
    items.append(...rows.map(([place, migration]) => row(at, place, migration)));
    details.append(items);
    box.append(details);
  }
  box.append(element("p", TOOLS[tool].hint, "hint"));
  return box;
}

function show(data: Read): void {
  const { histories, connection, path } = data;
  const place = [connection, ...path].join(" › ");
  const tools = histories.map(({ tool }) => TOOLS[tool].name).join(", ");
  showFacts(find(".status"), tools || "No migrations found", place);
  lists.replaceChildren(...histories.map((history, at) => section(at, history, data)));
  if (histories.length === 0) {
    lists.append(
      element("p", "There is no table of Flyway, Prisma or Rails here."),
      element(
        "p",
        "They may keep it in another schema, or under a name that says nothing of migrations.",
        "hint",
      ),
    );
  }
}

again.addEventListener("click", () => {
  vscode.postMessage({ type: "again" });
});

window.addEventListener("message", ({ data }: MessageEvent<ToMigrations>) => {
  switch (data.type) {
    case "reading":
      showMessage(message, "busy", "Reading the migrations…");
      break;
    case "read":
      showMessage(message, "ok", "");
      show(data);
      break;
    case "failed":
      showMessage(message, "error", data.message);
      break;
  }
  again.disabled = data.type === "reading";
  lists.inert = data.type === "reading";
});

vscode.postMessage({ type: "ready" });
