import type { ButtonName } from "../src/buttons.ts";
import type { ColumnRequest, GoToColumn, GridButtons } from "../src/messages.ts";
import { find, icon, keys } from "./ui.ts";
import type { Source, Viewer } from "./viewer.ts";

/** Their classes, in the grids that have them. */
const CLASSES: Record<ButtonName, string> = {
  row: "row-panel",
  chart: "open-chart",
  pivot: "open-pivot",
  format: "format",
  copyAs: "copy-as",
  related: "related",
  export: "export",
  compare: "compare",
  goToColumn: "go-to-column",
  transpose: "transpose",
};

interface Options {
  source: () => Source | undefined;
  viewer: Viewer;
  /** The answer to the first one comes back to `answer`. */
  ask: (request: ColumnRequest | { type: "chooseButtons" }) => void;
}

export interface Toolbar {
  /** After a change of the rows, when the other buttons are up to date. */
  draw(): void;
  /** Asks for the column to go to. */
  goToColumn(): void;
  answer(answer: GoToColumn | GridButtons): void;
}

/** The buttons that go in the menu, after those that are used the most. */
const RARE = [".open-pivot", ".format", ".related", ".compare"];

/** The buttons that both grids have for their own comfort, in a menu with those of `RARE`. */
export function createToolbar({ source, viewer, ask }: Options): Toolbar {
  const make = (name: string, look: Parameters<typeof icon>[0], label: string): HTMLElement => {
    const button = document.createElement("button");
    button.type = "button";
    button.className = `${name} quiet`;
    button.innerHTML = `${icon(look)} ${label}`;
    return button;
  };
  const goTo = make("go-to-column", "target", "Go to Column…");
  goTo.title = keys("⌃G", "Ctrl+G");
  const transpose = make("transpose", "swap", "Transpose");
  transpose.title = "Show the rows as columns";
  transpose.ariaPressed = "false";
  const choose = make("choose-buttons", "gear", "Choose Buttons…");

  const menu = document.createElement("div");
  menu.className = "menu";
  menu.popover = "auto";
  const opener = make("more-tools", "ellipsis", "More");
  opener.title = "More: pivot, format, go to a column…";
  (opener as HTMLButtonElement).popoverTargetElement = menu;
  find(".export").after(opener, menu);
  menu.append(
    ...RARE.flatMap((name) => document.querySelector(name) ?? []),
    goTo,
    transpose,
    choose,
  );
  menu.addEventListener("beforetoggle", () => {
    const { top, right } = opener.getBoundingClientRect();
    menu.style.right = `${String(Math.max(0, innerWidth - right))}px`;
    // Toward the side that has room: the buttons are above the results, and below the tables.
    const above = top > innerHeight / 2;
    menu.style.top = above ? "auto" : `${String(opener.getBoundingClientRect().bottom + 2)}px`;
    menu.style.bottom = above ? `${String(innerHeight - top + 2)}px` : "auto";
  });
  // Before the button does its work, which may open something else.
  menu.addEventListener(
    "click",
    () => {
      menu.hidePopover();
    },
    true,
  );

  function goToColumn(): void {
    const { columns = [], count = 0 } = source() ?? {};
    if (count > 0) {
      ask({ type: "goToColumn", columns, current: viewer.selected()?.column ?? null });
    }
  }
  goTo.addEventListener("click", goToColumn);
  transpose.addEventListener("click", () => {
    const on = transpose.ariaPressed !== "true";
    transpose.ariaPressed = String(on);
    viewer.transpose(on);
  });
  choose.addEventListener("click", () => {
    ask({ type: "chooseButtons" });
  });

  return {
    draw() {
      // Those of the grid come and go together.
      const { hidden } = find(".copy-as");
      goTo.hidden = transpose.hidden = choose.hidden = opener.hidden = hidden;
      if (hidden && menu.matches(":popover-open")) {
        menu.hidePopover();
      }
    },
    goToColumn,
    answer(answer) {
      if (answer.type === "buttons") {
        for (const [name, className] of Object.entries(CLASSES)) {
          const hidden = answer.hidden.some((other) => other === name);
          document.querySelector(`button.${className}`)?.classList.toggle("unwanted", hidden);
        }
        // Nobody would see that the grid is turned, nor how to turn it back.
        if (transpose.classList.contains("unwanted") && transpose.ariaPressed === "true") {
          transpose.click();
        }
      } else if (answer.column < (source()?.columns.length ?? 0)) {
        viewer.select(viewer.selected()?.row ?? viewer.firstRow(), answer.column);
        find(".scroller").focus();
      }
    },
  };
}
