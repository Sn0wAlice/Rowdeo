import type { Column, Format, Formatted, FormatRequest } from "../src/messages.ts";
import { choicesFor } from "./display.ts";
import type { Source, Viewer } from "./viewer.ts";

/** Values read to know which formats make sense. */
const SAMPLE = 50;

interface Options {
  source: () => Source | undefined;
  viewer: Viewer;
  button: HTMLButtonElement;
  /** What a format is kept under. */
  keyOf: (columns: Column[], column: number) => string;
  /** The answer comes back to `answer`. */
  ask: (request: FormatRequest) => void;
}

export interface Formatter {
  /** After a change of the selection or of the rows. */
  draw(): void;
  /** After a change of the columns. */
  show(): void;
  answer(answer: Formatted): void;
  /** Those kept from another time. */
  keep(formats: Record<string, Format>): void;
}

/** How the columns of a grid are shown, and the button that changes it. */
export function createFormatter(options: Options): Formatter {
  const { source, viewer, button, keyOf, ask } = options;
  let kept = new Map<string, Format>();
  /** Other rows may be on screen when the answer comes. */
  let asked = "";

  /** Of the selection, when it is in one only. */
  function selected(): number | undefined {
    const area = viewer.area();
    return area && area.left === area.right ? area.left : undefined;
  }

  function show(): void {
    const { columns = [] } = source() ?? {};
    viewer.formats(columns.map((_, column) => kept.get(keyOf(columns, column))));
  }

  button.addEventListener("click", () => {
    const rows = source();
    const column = selected();
    const name = column === undefined ? undefined : rows?.columns[column]?.name;
    if (!rows || column === undefined || name === undefined) {
      return;
    }
    const at = viewer.selected()?.row ?? 0;
    const first = Array.from({ length: Math.min(rows.count, SAMPLE) }, (_, index) => index);
    const values = [at, ...first].flatMap((index) => rows.get(index)[column] ?? []);
    asked = keyOf(rows.columns, column);
    ask({
      type: "format",
      column: name,
      choices: choicesFor(values),
      current: kept.get(asked) ?? null,
    });
  });

  return {
    draw() {
      button.disabled = selected() === undefined;
    },
    show,
    answer({ format }) {
      if (format) {
        kept.set(asked, format);
      } else {
        kept.delete(asked);
      }
      show();
    },
    keep(formats) {
      kept = new Map(Object.entries(formats));
      show();
    },
  };
}
