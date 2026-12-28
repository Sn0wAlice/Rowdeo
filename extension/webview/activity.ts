// What a server does now: who blocks whom, what runs, its figures and its replication. And, when it
// is opened, what cost the server the most. The statements are those of other people, and this page
// only holds the last answer.

import type {
  Activity,
  ActivityEnd,
  ActivitySession,
  FromActivity,
  Heaviest,
  HeavyStatement,
  Language,
  ToActivity,
} from "../src/messages.ts";
import { find, icon, showFacts, showMessage } from "./ui.ts";
import {
  blockers,
  costOf,
  doing,
  figureText,
  grouped,
  GROUPS,
  heavyFacts,
  holding,
  linkFacts,
  nameOf,
  nounOf,
  summary,
  titleOf,
  waiting,
  whoOf,
  type Blocker,
} from "./watching.ts";

declare function acquireVsCodeApi(): { postMessage(message: FromActivity): void };
const vscode = acquireVsCodeApi();

type Read = Extract<ToActivity, { type: "read" }>;

document.body.innerHTML = `
<header>
  <div class="status" role="status"></div>
  <span class="select"><select aria-label="Refresh">
    <option value="0">Refresh by hand</option>
    <option value="5">Every 5 seconds</option>
    <option value="30">Every 30 seconds</option>
  </select>${icon("chevron")}</span>
  <button type="button" class="again secondary">Refresh</button>
</header>
<main>
  <div class="message" role="alert" hidden></div>
  <div class="lists"></div>
  <div class="heaviest lists" hidden></div>
</main>`;

const again = find<HTMLButtonElement>(".again");
const every = find<HTMLSelectElement>("select");
const lists = find(".lists");
const message = find("main > .message");
/** What the user opened or closed, by session and by list: it outlives a refresh. */
const toggled = new Map<string, boolean>();
let before: { activity: Activity; at: number } | undefined;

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

/** `key` also says which one had the keyboard. */
function foldable(key: string, open: boolean, summaryText: Node | string): HTMLDetailsElement {
  const box = element("details");
  box.open = toggled.get(key) ?? open;
  const head = element("summary");
  head.dataset["key"] = key;
  head.append(summaryText);
  // Also called for its first state, which is then only written down.
  box.addEventListener("toggle", () => {
    toggled.set(key, box.open);
  });
  box.append(head);
  return box;
}

function endButton(session: ActivitySession, end: ActivityEnd, noun: string): HTMLElement {
  const button = element("button", `${titleOf(end, noun)}…`, "secondary");
  button.type = "button";
  button.dataset["key"] = `${end}:${session.id}`;
  button.addEventListener("click", () => {
    vscode.postMessage({ type: "end", id: session.id, end });
  });
  return button;
}

const oneLine = (statement: string): HTMLElement =>
  element("span", statement.replaceAll(/\s+/g, " "), "sql-line");

function whole(statement: string): HTMLElement {
  const code = element("pre", statement);
  code.tabIndex = 0;
  return code;
}

function factsOf(all: [string, string | null][]): HTMLElement {
  const facts = element("dl");
  for (const [name, value] of all) {
    if (value !== null) {
      facts.append(element("dt", name), element("dd", value));
    }
  }
  return facts;
}

function row(session: ActivitySession, data: Read): HTMLElement {
  const { activity, language, writable } = data;
  const noun = nounOf(language, session.ends);
  const words = element("span", "", "words");
  words.append(element("b", nameOf(session)), element("span", ` · ${doing(session)}`));
  for (const line of waiting(session, activity)) {
    words.append(element("span", line, "waits"));
  }
  if (session.statement !== null && session.state !== "idle") {
    words.append(oneLine(session.statement));
  }
  const box = foldable(`session:${session.id}:${session.began}`, false, words);
  const inside = element("div", "", "inside");
  inside.append(
    factsOf([
      ["Who", whoOf(session)],
      ["From", session.client],
      ["Since", session.began === "" ? null : session.began],
      ["Waits for", session.waits],
    ]),
  );
  if (session.statement !== null) {
    inside.append(element("p", session.state === "running" ? "It runs:" : "Its last statement:"));
    inside.append(whole(session.statement));
  }
  const ends = session.ends.filter((end) => end === "session" || session.state === "running");
  if (writable && ends.length > 0) {
    const buttons = element("div", "", "buttons");
    buttons.append(...ends.map((end) => endButton(session, end, noun)));
    inside.append(buttons);
  }
  box.append(inside);
  const item = element("li");
  item.append(box);
  return item;
}

/** Those behind it are always in sight, even when its own details are closed. */
function branch({ id, session, behind }: Blocker, data: Read): HTMLElement {
  const item = session ? row(session, data) : element("li");
  if (!session) {
    const words = element("div", "", "words unlisted");
    words.append(element("b", /^\d+$/.test(id) ? `${id}: not in the list` : id));
    words.append(...holding(id, data.activity).map((line) => element("span", line, "waits")));
    item.append(words);
  }
  if (behind.length > 0) {
    const items = element("ul", "", "behind");
    items.append(...behind.map((one) => branch(one, data)));
    item.append(items);
  }
  return item;
}

function figures({ figures: all }: Activity): HTMLElement {
  const box = element("dl", "", "figures");
  const elapsed = before ? (performance.now() - before.at) / 1000 : 0;
  for (const figure of all) {
    const old = before?.activity.figures.find(({ name }) => name === figure.name);
    const { value, hint } = figureText(figure, old, elapsed);
    const cell = element("div");
    cell.append(element("dt", figure.name), element("dd", value), element("dd", hint, "hint"));
    box.append(cell);
  }
  return box;
}

function replication({ role, links }: NonNullable<Activity["replication"]>): HTMLElement {
  const box = element("section");
  box.append(element("h2", "Replication"), element("p", role));
  const items = element("ul");
  for (const link of links) {
    const item = element("li", "", "link-row");
    const facts = linkFacts(link);
    item.append(element("b", link.name), element("span", facts === "" ? "" : ` · ${facts}`));
    if (link.problem !== null) {
      const problem = element("div");
      showMessage(problem, "warning", link.problem);
      item.append(problem);
    }
    items.append(item);
  }
  if (links.length > 0) {
    box.append(items);
  }
  return box;
}

function show(data: Read): void {
  const { activity, connection, language, writable } = data;
  const noun = nounOf(language, activity.sessions[0]?.ends ?? []);
  showFacts(find(".status"), ...summary(activity, noun), connection);
  const focused = (document.activeElement as HTMLElement | null)?.dataset["key"];
  const parts: HTMLElement[] = [];
  if (activity.figures.length > 0) {
    parts.push(figures(activity));
  }
  const tree = blockers(activity);
  const inTree = new Set<string>();
  const note = (all: Blocker[]): void => {
    for (const { id, behind } of all) {
      inTree.add(id);
      note(behind);
    }
  };
  note(tree);
  for (const [group, found] of grouped(activity)) {
    // The one that holds a lock is shown above those that wait for it, and only there.
    const sessions = group === "waiting" ? found : found.filter(({ id }) => !inTree.has(id));
    if (sessions.length === 0) {
      continue;
    }
    const { title, open } = GROUPS[group];
    const count = sessions.length.toLocaleString("en-US");
    const box = foldable(`group:${group}`, open, element("b", `${title} (${count})`));
    box.classList.add("group");
    const items = element("ul");
    items.append(
      ...(group === "waiting"
        ? tree.map((one) => branch(one, data))
        : sessions.map((session) => row(session, data))),
    );
    box.append(items);
    parts.push(box);
  }
  if (activity.sessions.length === 0) {
    parts.push(element("p", "Nothing else is connected or running now."));
  }
  if (activity.replication) {
    parts.push(replication(activity.replication));
  }
  const notes = [
    ...activity.notes,
    ...(writable || activity.sessions.length === 0
      ? []
      : ["This connection is read-only: it cannot stop anything."]),
    "The connection that reads this is left out.",
  ];
  parts.push(...notes.map((note) => element("p", note, "hint")));
  lists.replaceChildren(...parts);
  if (focused !== undefined) {
    const same = [...lists.querySelectorAll<HTMLElement>("[data-key]")];
    same.find(({ dataset }) => dataset["key"] === focused)?.focus();
  }
  every.value = String(data.every);
  heaviest.hidden = false;
  ({ language: spoken } = data);
  heavyTitle.textContent = `Heaviest ${language === "mongodb" ? "operations" : "statements"}`;
  before = { activity, at: performance.now() };
}

const heaviest = find(".heaviest");
const heavyTitle = element("b");
const heavyBox = foldable("heaviest", false, heavyTitle);
const heavyMessage = element("div", "", "message");
heavyMessage.hidden = true;
const heavyList = element("div");
let spoken: Language = "sql";
let counting = false;
heavyBox.classList.add("group");
heavyBox.append(heavyMessage, heavyList);
heaviest.append(heavyBox);

function askHeaviest(): void {
  if (!heavyBox.open || counting) {
    return;
  }
  counting = true;
  if (heavyList.childElementCount === 0) {
    showMessage(heavyMessage, "busy", "Reading what the server counted…");
  }
  vscode.postMessage({ type: "heaviest" });
}

function heavyRow(one: HeavyStatement): HTMLElement {
  const [sum, detail] = costOf(one);
  const words = element("span", "", "words");
  words.append(element("b", sum), element("span", ` · ${detail}`), oneLine(one.statement));
  const key = `heavy:${one.user ?? ""}:${one.database ?? ""}:${one.statement}`;
  const box = foldable(key, false, words);
  const inside = element("div", "", "inside");
  inside.append(factsOf(heavyFacts(one, spoken)), element("p", "What ran:"), whole(one.statement));
  box.append(inside);
  const item = element("li");
  item.append(box);
  return item;
}

function showHeaviest({ statements, covers, notes }: Heaviest): void {
  const parts: HTMLElement[] = [];
  if (statements.length > 0) {
    const items = element("ul");
    items.append(...statements.map(heavyRow));
    parts.push(element("p", `Those that took the most time in all. ${covers}`, "hint"), items);
  } else {
    parts.push(element("p", "The server gave none."));
  }
  parts.push(...notes.map((note) => element("p", note, "hint")));
  heavyList.replaceChildren(...parts);
}

heavyBox.addEventListener("toggle", askHeaviest);
again.addEventListener("click", () => {
  vscode.postMessage({ type: "again" });
  askHeaviest();
});
every.addEventListener("change", () => {
  vscode.postMessage({ type: "every", seconds: Number(every.value) });
});

window.addEventListener("message", ({ data }: MessageEvent<ToActivity>) => {
  switch (data.type) {
    case "reading":
      // Said only the first time, so that nothing moves at each refresh.
      if (!before) {
        showMessage(message, "busy", "Reading what the server does…");
      }
      break;
    case "read":
      showMessage(message, "ok", "");
      show(data);
      break;
    case "failed":
      showMessage(message, "error", data.message);
      every.value = "0";
      break;
    case "heaviest":
      counting = false;
      showMessage(heavyMessage, "ok", "");
      showHeaviest(data.heaviest);
      return;
    case "heaviestFailed":
      counting = false;
      showMessage(heavyMessage, "error", data.message);
      return;
  }
  // Not `disabled`: it would take the keyboard away at each refresh.
  again.setAttribute("aria-busy", String(data.type === "reading"));
});

vscode.postMessage({ type: "ready" });
