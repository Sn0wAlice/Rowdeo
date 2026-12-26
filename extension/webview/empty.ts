import { SCENES } from "./scenes.ts";

export interface Action {
  label: string;
  run: () => void;
}

/** What to say where there are no rows, and what to do about it. */
export interface Empty {
  scene: keyof typeof SCENES;
  title: string;
  text?: string;
  /** The first one stands out. */
  actions?: Action[];
}

/** Adds an empty state to `host`. It starts again only when what it shows changes. */
export function createEmpty(host: HTMLElement): (state: Empty | undefined) => void {
  const box = document.createElement("div");
  box.className = "empty";
  box.hidden = true;
  host.append(box);
  let shown = "";
  return (state) => {
    const key = state ? JSON.stringify(state) : "";
    if (key === shown) {
      return;
    }
    shown = key;
    box.hidden = !state;
    if (!state) {
      box.replaceChildren();
      return;
    }
    box.classList.toggle("waiting", state.scene === "twirl");
    // Only our own drawings go through innerHTML.
    box.innerHTML = `<svg class="scene" viewBox="0 0 160 110" aria-hidden="true">${SCENES[state.scene]}</svg><div class="words"><h2></h2><p></p><div class="actions"></div></div>`;
    const [title, text, actions] = ["h2", "p", ".actions"].map((part) => box.querySelector(part));
    title?.append(state.title);
    text?.append(state.text ?? "");
    state.actions?.forEach(({ label, run }, index) => {
      const button = document.createElement("button");
      button.className = index === 0 ? "" : "secondary";
      button.textContent = label;
      button.addEventListener("click", run);
      actions?.append(button);
    });
  };
}
