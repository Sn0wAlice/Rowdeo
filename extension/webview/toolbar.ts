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

/** The buttons that both grids have for their own comfort, after all the others. */
export function createToolbar({ source, viewer, ask }: Options): Toolbar {
  const make = (name: string, look: Parameters<typeof icon>[0], title: string): HTMLElement => {
    const button = document.createElement("button");
    button.type = "button";
    button.className = `${name} quiet square`;
    button.title = title;
    button.innerHTML = icon(look);
    return button;
  };
  const goTo = make("go-to-column", "target", `Go to Column… (${keys("⌃G", "Ctrl+G")})`);
  goTo.ariaLabel = "Go to Column…";
  const transpose = make("transpose", "swap", "Transpose: show the rows as columns");
  transpose.ariaLabel = "Transpose";
  transpose.ariaPressed = "false";
  const choose = make("choose-buttons", "gear", "Choose Buttons…");
  choose.ariaLabel = "Choose Buttons…";
  (document.querySelector(".compare") ?? find(".export")).after(goTo, transpose, choose);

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
      goTo.hidden = transpose.hidden = choose.hidden = find(".copy-as").hidden;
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
