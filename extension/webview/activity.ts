// What a server does now: who waits, what runs, its figures and its replication. The statements are
// those of other people, and this page only holds the last answer.

import type {
  Activity,
  ActivityEnd,
  ActivitySession,
  FromActivity,
  ToActivity,
} from "../src/messages.ts";
import { find, icon, showFacts, showMessage } from "./ui.ts";
import {
  doing,
  figureText,
  grouped,
  GROUPS,
  linkFacts,
  nameOf,
  nounOf,
  summary,
  titleOf,
  waiting,
  whoOf,
  type Group,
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

function row(session: ActivitySession, group: Group, data: Read): HTMLElement {
  const { activity, language, writable } = data;
  const noun = nounOf(language, session.ends);
  const words = element("span", "", "words");
  words.append(element("b", nameOf(session)), element("span", ` · ${doing(session)}`));
  for (const line of waiting(session, activity)) {
    words.append(element("span", line, "waits"));
  }
  if (session.statement !== null && group !== "idle") {
    words.append(element("span", session.statement.replaceAll(/\s+/g, " "), "sql-line"));
  }
  const box = foldable(`session:${session.id}:${session.began}`, false, words);
  const facts = element("dl");
  for (const [name, value] of [
    ["Who", whoOf(session)],
    ["From", session.client],
    ["Since", session.began === "" ? null : session.began],
    ["Waits for", session.waits],
  ] as const) {
    if (value !== null) {
      facts.append(element("dt", name), element("dd", value));
    }
  }
  const inside = element("div", "", "inside");
  inside.append(facts);
  if (session.statement !== null) {
    inside.append(element("p", session.state === "running" ? "It runs:" : "Its last statement:"));
    const code = element("pre", session.statement);
    code.tabIndex = 0;
    inside.append(code);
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
  for (const [group, sessions] of grouped(activity)) {
    const { title, open } = GROUPS[group];
    const count = sessions.length.toLocaleString("en-US");
    const box = foldable(`group:${group}`, open, element("b", `${title} (${count})`));
    box.classList.add("group");
    const items = element("ul");
    items.append(...sessions.map((session) => row(session, group, data)));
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
  before = { activity, at: performance.now() };
}

again.addEventListener("click", () => {
  vscode.postMessage({ type: "again" });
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
  }
  // Not `disabled`: it would take the keyboard away at each refresh.
  again.setAttribute("aria-busy", String(data.type === "reading"));
});

vscode.postMessage({ type: "ready" });
