// What every webview is made of. The styles are in `base.css`.

import add from "@vscode/codicons/src/icons/add.svg";
import go from "@vscode/codicons/src/icons/arrow-right.svg";
import down from "@vscode/codicons/src/icons/arrow-down.svg";
import up from "@vscode/codicons/src/icons/arrow-up.svg";
import chevron from "@vscode/codicons/src/icons/chevron-down.svg";
import close from "@vscode/codicons/src/icons/close.svg";
import compare from "@vscode/codicons/src/icons/git-compare.svg";
import copy from "@vscode/codicons/src/icons/copy.svg";
import undo from "@vscode/codicons/src/icons/discard.svg";
import error from "@vscode/codicons/src/icons/error.svg";
import gear from "@vscode/codicons/src/icons/gear.svg";
import pin from "@vscode/codicons/src/icons/pin.svg";
import swap from "@vscode/codicons/src/icons/arrow-swap.svg";
import target from "@vscode/codicons/src/icons/target.svg";
import exported from "@vscode/codicons/src/icons/export.svg";
import external from "@vscode/codicons/src/icons/link-external.svg";
import filter from "@vscode/codicons/src/icons/filter.svg";
import filtered from "@vscode/codicons/src/icons/filter-filled.svg";
import graph from "@vscode/codicons/src/icons/graph.svg";
import bookmark from "@vscode/codicons/src/icons/bookmark.svg";
import busy from "@vscode/codicons/src/icons/loading.svg";
import panel from "@vscode/codicons/src/icons/layout-sidebar-right.svg";
import ruler from "@vscode/codicons/src/icons/symbol-ruler.svg";
import lock from "@vscode/codicons/src/icons/lock.svg";
import ellipsis from "@vscode/codicons/src/icons/ellipsis.svg";
import ok from "@vscode/codicons/src/icons/pass.svg";
import references from "@vscode/codicons/src/icons/references.svg";
import guess from "@vscode/codicons/src/icons/question.svg";
import redo from "@vscode/codicons/src/icons/redo.svg";
import play from "@vscode/codicons/src/icons/play.svg";
import refresh from "@vscode/codicons/src/icons/refresh.svg";
import search from "@vscode/codicons/src/icons/search.svg";
import table from "@vscode/codicons/src/icons/table.svg";
import trash from "@vscode/codicons/src/icons/trash.svg";
import unlock from "@vscode/codicons/src/icons/unlock.svg";
import warning from "@vscode/codicons/src/icons/warning.svg";

const ICONS = {
  add,
  bookmark,
  busy,
  chevron,
  close,
  compare,
  copy,
  down,
  ellipsis,
  error,
  export: exported,
  external,
  filter,
  filtered,
  gear,
  go,
  guess,
  graph,
  lock,
  ok,
  panel,
  pin,
  play,
  redo,
  references,
  refresh,
  ruler,
  search,
  swap,
  table,
  target,
  trash,
  undo,
  unlock,
  up,
  warning,
};

/** Markup of a codicon, the icons of VS Code. */
export const icon = (name: keyof typeof ICONS): string =>
  `<span class="icon icon-${name}" aria-hidden="true">${ICONS[name]}</span>`;

/** The keys of a shortcut, as this system writes them. */
export const keys = (mac: string, others: string): string =>
  navigator.platform.startsWith("Mac") ? mac : others;

export function find<T extends HTMLElement>(selector: string): T {
  const element = document.querySelector<T>(selector);
  if (!element) {
    throw new Error(`no ${selector}`);
  }
  return element;
}

/** The keyboard came to this webview, or left it. */
export function onFocus(tell: (focused: boolean) => void): void {
  window.addEventListener("focus", () => {
    tell(true);
  });
  window.addEventListener("blur", () => {
    tell(false);
  });
  if (document.hasFocus()) {
    tell(true);
  }
}

/**
 * A link to `url`, which `open` receives. It has no `href`: VS Code would open it without asking.
 */
export function linkElement(
  url: string,
  open: (url: string) => void,
  ...children: (Node | string)[]
): HTMLElement {
  const link = document.createElement("a");
  link.role = "link";
  link.tabIndex = 0;
  link.title = url;
  link.append(...children);
  link.addEventListener("click", () => {
    open(url);
  });
  link.addEventListener("keydown", (event) => {
    if (event.key === "Enter") {
      event.preventDefault();
      open(url);
    }
  });
  return link;
}

/** Shows a message in `box`, or hides it when there is nothing to say. */
export function showMessage(
  box: HTMLElement,
  kind: "error" | "warning" | "ok" | "busy",
  text: string,
): void {
  box.hidden = text === "";
  box.className = `message ${kind}`;
  box.innerHTML = `${icon(kind)}<div><b></b></div>`;
  // The first line is the message, the next ones its details. Copied, it is the same text.
  const [first = "", ...details] = text.split("\n");
  box.querySelector("b")?.append(first);
  box.querySelector("div")?.append(details.map((line) => `\n${line}`).join(""));
}

/** The fact that matters, then the others in a quieter tone. */
export function showFacts(box: HTMLElement, first: string, ...others: string[]): void {
  const main = document.createElement("b");
  main.textContent = first;
  box.replaceChildren(main, others.map((fact) => ` · ${fact}`).join(""));
}
