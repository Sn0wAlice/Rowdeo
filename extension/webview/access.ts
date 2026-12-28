// The accounts of a server, and what each may do. The rights of one are only read once it is open.
// The page asks for a change; the extension asks the user for the rest, passwords too.

import type { Account, FromAccess, Right, Rights, ToAccess, Who } from "../src/messages.ts";
import { called, facts, grouped, keyOf, nameOf, offers, OFFERS, rightText } from "./admitting.ts";
import { find, showFacts, showMessage } from "./ui.ts";

declare function acquireVsCodeApi(): { postMessage(message: FromAccess): void };
const vscode = acquireVsCodeApi();

type Read = Extract<ToAccess, { type: "read" }>;

document.body.innerHTML = `
<header>
  <div class="status" role="status"></div>
  <input type="search" class="input" placeholder="Find an account" aria-label="Find an account" />
  <button type="button" class="again secondary">Refresh</button>
  <button type="button" class="new" hidden>New…</button>
</header>
<main>
  <div class="message" role="alert" hidden></div>
  <div class="lists"></div>
</main>`;

const again = find<HTMLButtonElement>(".again");
const create = find<HTMLButtonElement>(".new");
const search = find<HTMLInputElement>("input");
const lists = find(".lists");
const message = find("main > .message");
/** What the user opened or closed, by account and by list: it outlives a refresh. */
const toggled = new Map<string, boolean>();
let data: Read | undefined;
/** By account, since the last reading: an error is a text. */
let rights = new Map<string, Rights | string>();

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
function foldable(key: string, open: boolean, ...words: (Node | string)[]): HTMLDetailsElement {
  const box = element("details");
  box.open = toggled.get(key) ?? open;
  const head = element("summary");
  head.dataset["key"] = key;
  head.append(...words);
  box.addEventListener("toggle", () => {
    toggled.set(key, box.open);
  });
  box.append(head);
  return box;
}

function button(text: string, label: string, ask: FromAccess): HTMLButtonElement {
  const made = element("button", text, "secondary");
  made.type = "button";
  made.ariaLabel = label;
  made.dataset["key"] = JSON.stringify(ask);
  made.addEventListener("click", () => {
    vscode.postMessage(ask);
  });
  return made;
}

function given(first: string, then: string, ...buttons: HTMLElement[]): HTMLElement {
  const item = element("li", "", "given");
  const words = element("span");
  words.append(element("b", first), then === "" ? "" : ` · ${then}`);
  const side = element("span");
  side.append(...buttons);
  item.append(words, ...(buttons.length > 0 ? [side] : []));
  return item;
}

function rolesOf({ who, roles, fixed }: Account, { writable, access }: Read): HTMLElement[] {
  if (roles.length === 0) {
    return [];
  }
  const list = element("ul");
  for (const { role, asleep, detail } of roles) {
    const said = [
      ...(asleep ? ["not active by itself"] : []),
      ...(detail === null ? [] : [detail]),
    ];
    const name = nameOf(role);
    const change = writable && fixed === null;
    list.append(
      given(
        name,
        said.join(" · "),
        ...(change && asleep && access.wakes
          ? [button("Make Active…", `Make ${name} active`, { type: "wake", who, role })]
          : []),
        ...(change ? [button("Remove…", `Remove from ${name}`, { type: "leave", who, role })] : []),
      ),
    );
  }
  return [element("h3", "Roles"), list];
}

function rightsOf({ who, fixed }: Account, writable: boolean): HTMLElement[] {
  const found = rights.get(keyOf(who));
  if (found === undefined) {
    return [element("p", "Reading its rights…", "hint")];
  }
  if (typeof found === "string") {
    const box = element("div");
    showMessage(box, "error", found);
    return [box];
  }
  const row = (right: Right): HTMLElement =>
    given(
      right.on,
      rightText(right),
      ...(writable && fixed === null && right.scope !== null
        ? [button("Take Back…", `Take back on ${right.on}`, { type: "revoke", who, right })]
        : []),
    );
  const list = element("ul");
  list.append(...found.rights.map(row));
  return [
    element("h3", "Its own rights"),
    found.rights.length > 0 ? list : element("p", "None. It may have some through roles.", "hint"),
    ...found.notes.map((note) => element("p", note, "hint")),
  ];
}

function fill(inside: HTMLElement, account: Account, read: Read): void {
  const { writable, access } = read;
  const { who, fixed } = account;
  const all = writable ? offers(account, access) : [];
  const buttons = element("div", "", "buttons");
  buttons.append(
    ...all.map((offer) =>
      button(OFFERS[offer], `${OFFERS[offer].replace("…", "")}: ${called(who)}`, {
        type: offer,
        who,
      }),
    ),
  );
  inside.replaceChildren(
    ...(fixed === null ? [] : [element("p", fixed, "hint")]),
    ...rolesOf(account, read),
    ...rightsOf(account, writable),
    ...(all.length > 0 ? [buttons] : []),
  );
}

function row(account: Account, read: Read): HTMLElement {
  const key = keyOf(account.who);
  const words = element("span", "", "words");
  const said = facts(account);
  words.append(element("b", nameOf(account.who)), said === "" ? "" : ` · ${said}`);
  const box = foldable(key, false, words);
  const inside = element("div", "", "inside");
  inside.dataset["of"] = key;
  box.append(inside);
  // Also called for its first state, when that is open.
  box.addEventListener("toggle", () => {
    if (box.open) {
      fill(inside, account, read);
      if (!rights.has(key)) {
        vscode.postMessage({ type: "rights", who: account.who });
      }
    }
  });
  const item = element("li");
  item.append(box);
  return item;
}

function show(): void {
  if (!data) {
    return;
  }
  const read = data;
  const { accounts, connection, writable, access } = read;
  const count = accounts.accounts.length.toLocaleString("en-US");
  showFacts(find(".status"), `${count} accounts`, connection);
  const focused = (document.activeElement as HTMLElement | null)?.dataset["key"];
  const groups = grouped(accounts.accounts, search.value);
  const parts: HTMLElement[] = groups.map(([label, group]) => {
    const open = label !== "Built-in" || search.value !== "";
    const title = element("b", `${label} (${group.length.toLocaleString("en-US")})`);
    const box = foldable(`list:${label}`, open, title);
    box.className = "group";
    const items = element("ul");
    items.append(...group.map((account) => row(account, read)));
    box.append(items);
    return box;
  });
  if (groups.length === 0) {
    parts.push(element("p", "No account has this in its name.", "hint"));
  }
  const notes = [
    ...accounts.notes,
    ...(writable ? [] : ["This connection is read-only: it cannot change anything here."]),
  ];
  parts.push(...notes.map((note) => element("p", note, "hint")));
  lists.replaceChildren(...parts);
  create.hidden = !writable || access.makers.length === 0;
  refocus(focused);
}

function refocus(key: string | undefined): void {
  if (key !== undefined) {
    const same = [...lists.querySelectorAll<HTMLElement>("[data-key]")];
    same.find(({ dataset }) => dataset["key"] === key)?.focus();
  }
}

function learn(who: Who, found: Rights | string): void {
  const key = keyOf(who);
  rights.set(key, found);
  const account = data?.accounts.accounts.find((one) => keyOf(one.who) === key);
  const inside = [...lists.querySelectorAll<HTMLElement>("[data-of]")].find(
    ({ dataset }) => dataset["of"] === key,
  );
  if (account && inside && data) {
    const focused = (document.activeElement as HTMLElement | null)?.dataset["key"];
    fill(inside, account, data);
    refocus(focused);
  }
}

again.addEventListener("click", () => {
  vscode.postMessage({ type: "again" });
});
create.addEventListener("click", () => {
  vscode.postMessage({ type: "create" });
});
search.addEventListener("input", show);

window.addEventListener("message", ({ data: said }: MessageEvent<ToAccess>) => {
  switch (said.type) {
    case "reading":
      if (!data) {
        showMessage(message, "busy", "Reading the accounts…");
      }
      break;
    case "read":
      showMessage(message, "ok", "");
      data = said;
      rights = new Map();
      show();
      break;
    case "rights":
      learn(said.who, said.rights);
      return;
    case "noRights":
      learn(said.who, said.message);
      return;
    case "failed":
      showMessage(message, "error", said.message);
      break;
  }
  // Not `disabled`: it would take the keyboard away at each refresh.
  again.setAttribute("aria-busy", String(said.type === "reading"));
});

vscode.postMessage({ type: "ready" });
