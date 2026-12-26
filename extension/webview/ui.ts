// What every webview is made of. The styles are in `base.css`.

import add from "@vscode/codicons/src/icons/add.svg";
import down from "@vscode/codicons/src/icons/arrow-down.svg";
import up from "@vscode/codicons/src/icons/arrow-up.svg";
import chevron from "@vscode/codicons/src/icons/chevron-down.svg";
import close from "@vscode/codicons/src/icons/close.svg";
import copy from "@vscode/codicons/src/icons/copy.svg";
import undo from "@vscode/codicons/src/icons/discard.svg";
import error from "@vscode/codicons/src/icons/error.svg";
import busy from "@vscode/codicons/src/icons/loading.svg";
import ok from "@vscode/codicons/src/icons/pass.svg";
import redo from "@vscode/codicons/src/icons/redo.svg";
import refresh from "@vscode/codicons/src/icons/refresh.svg";
import search from "@vscode/codicons/src/icons/search.svg";
import trash from "@vscode/codicons/src/icons/trash.svg";
import unlock from "@vscode/codicons/src/icons/unlock.svg";
import warning from "@vscode/codicons/src/icons/warning.svg";

const ICONS = {
  add,
  busy,
  chevron,
  close,
  copy,
  down,
  error,
  ok,
  redo,
  refresh,
  search,
  trash,
  undo,
  unlock,
  up,
  warning,
};

/** Markup of a codicon, the icons of VS Code. */
export const icon = (name: keyof typeof ICONS): string =>
  `<span class="icon icon-${name}" aria-hidden="true">${ICONS[name]}</span>`;

export function find<T extends HTMLElement>(selector: string): T {
  const element = document.querySelector<T>(selector);
  if (!element) {
    throw new Error(`no ${selector}`);
  }
  return element;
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
