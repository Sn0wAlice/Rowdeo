import type { Column } from "../src/messages.ts";
import type { Value } from "./edits.ts";
import { visibleRows } from "./rows.ts";
import { find, icon } from "./ui.ts";

const ROW_HEIGHT = 24;
/** Of a character, and of the space around the text of a cell. */
const CHAR = 7.3;
const PADDING = 26;
/** Longer texts are cut in the cells; the side panel shows them whole. */
const CELL_CHARS = 300;

/** What the grid shows. */
export interface Source {
  readonly columns: Column[];
  readonly count: number;
  get(index: number): readonly Value[];
  /** Instead of the number of the row. */
  label?(index: number): string;
  /** Classes of a row and of a cell with unsaved changes. */
  rowMark?(index: number): string | undefined;
  cellMark?(index: number, column: number): string | undefined;
}

interface Options {
  /** Makes the headers buttons. */
  onSort?: (column: string) => void;
  /** The last rows are on screen. */
  onEnd?: () => void;
  onSelect?: () => void;
  canEdit?: (row: number) => boolean;
  onEdit?: (row: number, column: number, value: string) => void;
}

export interface Viewer {
  /** Replaces the columns and the rows, and goes back to the top. */
  show(source: Source | undefined): void;
  /** After a change of the number of rows. */
  draw(): void;
  /** Same columns, other rows: the widths stay. */
  replace(source: Source): void;
  /** Arrow next to the sorted column. */
  sorted(column: string | undefined, descending: boolean): void;
  selected(): { row: number; column: number } | undefined;
  select(row: number, column: number): void;
}

export const number = new Intl.NumberFormat("en-US");
export const plural = (count: number, noun: string): string =>
  `${number.format(count)} ${noun}${count === 1 ? "" : "s"}`;
export const duration = (ms: number): string =>
  ms < 1000 ? `${ms.toFixed(0)} ms` : `${(ms / 1000).toFixed(1)} s`;

/** Database content only ever goes through `textContent`: it cannot become markup. */
function cell(className: string, text: string): HTMLElement {
  const element = document.createElement("div");
  element.className = className;
  element.textContent = text;
  return element;
}

/** Numbers line up on the right. Not those that start with 0: a code, a phone number. */
const NUMBER = /^(-?(0|[1-9]\d*)(\.\d+)?|nan|-?inf(inity)?)$/i;

const text = (value: Value): string => value ?? (value === null ? "NULL" : "DEFAULT");

/** Fills `main` with a grid that only draws the visible rows, and a side panel for long values. */
export function createViewer(main: HTMLElement, options: Options = {}): Viewer {
  main.innerHTML = `
  <div class="scroller" role="grid" aria-label="Results" aria-readonly="true" tabindex="0" hidden>
    <div class="head" role="row"></div>
    <div class="space"><div class="rows" role="presentation"></div></div>
  </div>
  <aside aria-label="Value" hidden>
    <div><strong></strong><small></small><button class="close quiet square" aria-label="Close" title="Close (Escape)">${icon("close")}</button></div>
    <div class="value" tabindex="0"></div>
  </aside>`;
  const scroller = find(".scroller");
  const head = find(".head");
  const space = find(".space");
  const body = find(".rows");
  const aside = find("aside");

  let rows: Source | undefined;
  let widths: number[] = [];
  let numeric: boolean[] = [];
  /** Of the row numbers. */
  let corner = 0;
  let selected: { row: number; column: number } | undefined;

  /** Columns are sized after the first rows. */
  function show(source: Source | undefined): void {
    rows = source;
    selected = undefined;
    aside.hidden = true;
    options.onSelect?.();
    scroller.hidden = !rows?.columns.length;
    head.replaceChildren();
    if (!rows?.columns.length) {
      return;
    }
    const { count, columns } = rows;
    const sample = Array.from({ length: Math.min(count, 50) }, (_, i) => rows?.get(i) ?? []);
    widths = columns.map(({ name, typeName }, column) => {
      const lengths = sample.map((row) => row[column]?.length ?? 4);
      const chars = Math.max(name.length + typeName.length + (options.onSort ? 4 : 2), ...lengths);
      return Math.min(Math.max(chars * CHAR + PADDING, 64), 360);
    });
    numeric = columns.map((_, column) => {
      const values = sample.flatMap((row) => row[column] ?? []);
      return values.length > 0 && values.every((value) => NUMBER.test(value));
    });
    corner = 0;
    head.append(cell("th corner", ""));
    columns.forEach(({ name, typeName }, column) => {
      const header = cell(numeric[column] ? "th number" : "th", "");
      const label = document.createElement(options.onSort ? "button" : "span");
      label.className = "name";
      label.textContent = name;
      if (options.onSort) {
        label.addEventListener("click", () => options.onSort?.(name));
      }
      header.setAttribute("role", "columnheader");
      header.title = `${name} (${typeName})`;
      const type = document.createElement("small");
      type.textContent = typeName;
      const arrow = document.createElement("span");
      arrow.className = "arrow";
      const grip = document.createElement("i");
      grip.addEventListener("pointerdown", (event) => {
        resize(event, column);
      });
      header.append(label, arrow, type, grip);
      head.append(header);
    });
    scroller.setAttribute("aria-colcount", String(rows.columns.length));
    scroller.scrollTo(0, 0);
    showWidths();
  }

  function showWidths(): void {
    const columns = widths.map((width) => `${width.toFixed(0)}px`).join(" ");
    scroller.style.setProperty("--columns", `${corner.toFixed(0)}px ${columns}`);
  }

  function resize(event: PointerEvent, column: number): void {
    const grip = event.currentTarget as HTMLElement;
    const from = event.clientX - (widths[column] ?? 0);
    grip.setPointerCapture(event.pointerId);
    grip.onpointermove = (move) => {
      widths[column] = Math.max(40, move.clientX - from);
      showWidths();
    };
    grip.onpointerup = () => {
      grip.onpointermove = null;
    };
  }

  // ponytail: draws every column of the visible rows; draw only the visible ones if results with
  // hundreds of columns feel slow.
  function drawRows(): void {
    if (!rows?.columns.length) {
      return;
    }
    const viewHeight = scroller.clientHeight - head.offsetHeight;
    const view = visibleRows(rows.count, ROW_HEIGHT, scroller.scrollTop, viewHeight);
    space.style.height = `${String(view.height)}px`;
    body.style.transform = `translateY(${String(view.top)}px)`;
    scroller.setAttribute("aria-rowcount", String(rows.count));
    const digits = Math.max(3, number.format(rows.count).length);
    if (corner !== digits * CHAR + PADDING) {
      corner = digits * CHAR + PADDING;
      showWidths();
    }
    const lines: HTMLElement[] = [];
    for (let index = view.first; index < view.last; index++) {
      const line = cell(index % 2 ? "row odd" : "row", "");
      line.setAttribute("role", "row");
      line.setAttribute("aria-rowindex", String(index + 1));
      line.classList.add(...(rows.rowMark?.(index)?.split(" ") ?? []));
      line.classList.toggle("current", selected?.row === index);
      line.append(cell("corner", rows.label?.(index) ?? number.format(index + 1)));
      rows.get(index).forEach((value, column) => {
        const element = cell(value == null ? "null" : "", text(value).slice(0, CELL_CHARS));
        element.classList.add(...(rows?.cellMark?.(index, column)?.split(" ") ?? []));
        element.classList.toggle("number", numeric[column] ?? false);
        element.setAttribute("role", "gridcell");
        element.dataset["row"] = String(index);
        element.dataset["column"] = String(column);
        if (selected?.row === index && selected.column === column) {
          element.id = "selected";
          element.setAttribute("aria-selected", "true");
        }
        line.append(element);
      });
      lines.push(line);
    }
    body.replaceChildren(...lines);
    if (view.last >= rows.count) {
      options.onEnd?.();
    }
  }

  let drawing = false;
  function draw(): void {
    if (!drawing) {
      drawing = true;
      requestAnimationFrame(() => {
        drawing = false;
        drawRows();
      });
    }
  }

  function select(row: number, column: number): void {
    if (!rows?.count) {
      return;
    }
    row = Math.max(0, Math.min(row, rows.count - 1));
    column = Math.max(0, Math.min(column, rows.columns.length - 1));
    selected = { row, column };
    scroller.setAttribute("aria-activedescendant", "selected");

    const viewHeight = scroller.clientHeight - head.offsetHeight;
    const view = visibleRows(rows.count, ROW_HEIGHT, scroller.scrollTop, viewHeight);
    const fitting = Math.floor(viewHeight / ROW_HEIGHT);
    if (row < view.first || row >= view.first + fitting) {
      const first = row < view.first ? row : row - fitting + 1;
      const scaled = view.height < rows.count * ROW_HEIGHT;
      scroller.scrollTop = scaled
        ? (first / (rows.count - fitting)) * (view.height - viewHeight)
        : first * ROW_HEIGHT;
    }
    const left = widths.slice(0, column).reduce((sum, width) => sum + width, 0);
    const right = left + (widths[column] ?? 0) + corner;
    if (left < scroller.scrollLeft) {
      scroller.scrollLeft = left;
    } else if (right > scroller.scrollLeft + scroller.clientWidth) {
      scroller.scrollLeft = right - scroller.clientWidth;
    }
    if (!aside.hidden) {
      showValue();
    }
    options.onSelect?.();
    draw();
  }

  function selectedValue(): Value {
    return selected && rows?.get(selected.row)[selected.column];
  }

  /** Edits the selected cell in place, or shows it when it cannot be. */
  function edit(): void {
    if (!selected || !options.canEdit?.(selected.row)) {
      showValue();
      return;
    }
    const { row, column } = selected;
    const before = selectedValue();
    // Not an input: it would drop the line breaks.
    const editor = document.createElement("textarea");
    editor.className = numeric[column] ? "editor number" : "editor";
    editor.setAttribute("aria-label", rows?.columns[column]?.name ?? "");
    editor.placeholder = before == null ? text(before) : "";
    editor.value = before ?? "";
    const shown = editor.value;
    const left = widths.slice(0, column).reduce((sum, width) => sum + width, corner);
    const lines = Math.min(shown.split("\n").length, 8);
    editor.style.left = `${String(left)}px`;
    editor.style.top = `${String(head.offsetHeight + row * ROW_HEIGHT)}px`;
    editor.style.width = `${String(Math.max(widths[column] ?? 0, lines > 1 ? 300 : 120))}px`;
    editor.style.height = `${String(lines * ROW_HEIGHT)}px`;
    let open = true;
    const close = (save: boolean): void => {
      if (!open) {
        return;
      }
      open = false;
      let value = editor.value;
      editor.remove();
      if (save && value !== shown) {
        // The text area turns every line break into \n.
        if (before?.includes("\r\n")) {
          value = value.replaceAll("\n", "\r\n");
        }
        options.onEdit?.(row, column, value);
      }
    };
    editor.addEventListener("blur", () => {
      close(true);
    });
    editor.addEventListener("keydown", (event) => {
      event.stopPropagation();
      const enter = event.key === "Enter" && !event.shiftKey && !event.altKey;
      if (event.isComposing || !(enter || event.key === "Tab" || event.key === "Escape")) {
        return;
      }
      event.preventDefault();
      close(event.key !== "Escape");
      scroller.focus();
      if (event.key === "Tab") {
        select(row, column + (event.shiftKey ? -1 : 1));
      }
    });
    scroller.append(editor);
    editor.focus({ preventScroll: true });
    editor.select();
  }

  function showValue(): void {
    const value = selectedValue();
    if (!selected) {
      return;
    }
    const { name = "", typeName = "" } = rows?.columns[selected.column] ?? {};
    find("aside strong").textContent = name;
    find("aside small").textContent = typeName;
    const box = find(".value");
    // An empty text would look like a broken panel.
    box.textContent = value === "" ? "Empty text" : text(value);
    box.classList.toggle("null", !value);
    aside.hidden = false;
  }

  find(".close").addEventListener("click", () => {
    aside.hidden = true;
    scroller.focus();
  });
  scroller.addEventListener("scroll", draw);
  new ResizeObserver(draw).observe(scroller);
  body.addEventListener("mousedown", (event) => {
    const { row, column } = (event.target as HTMLElement).dataset;
    if (row === undefined || column === undefined) {
      return;
    }
    select(Number(row), Number(column));
    // Not `dblclick`: the first click draws the cells again, and the browser then sees two
    // clicks on different elements.
    if (event.detail === 2) {
      // Or the focus would leave the editor at once.
      event.preventDefault();
      edit();
    }
  });
  scroller.addEventListener("keydown", (event) => {
    if (event.target !== scroller) {
      return; // A header button.
    }
    const { row, column } = selected ?? { row: 0, column: 0 };
    const page = Math.floor(scroller.clientHeight / ROW_HEIGHT) - 2;
    const last = (rows?.count ?? 1) - 1;
    const jump = event.metaKey || event.ctrlKey;
    const moves: Record<string, [number, number]> = {
      ArrowUp: [jump ? 0 : row - 1, column],
      ArrowDown: [jump ? last : row + 1, column],
      ArrowLeft: [row, column - 1],
      ArrowRight: [row, column + 1],
      PageUp: [row - page, column],
      PageDown: [row + page, column],
      Home: [row, 0],
      End: [row, Infinity],
    };
    const move = moves[event.key];
    if (move) {
      event.preventDefault();
      select(...move);
    } else if (event.key === "Enter" || event.key === "F2") {
      event.preventDefault();
      edit();
    } else if (event.key === " ") {
      event.preventDefault();
      showValue();
    } else if (event.key === "Escape") {
      aside.hidden = true;
    }
  });
  document.addEventListener("copy", (event) => {
    const value = selectedValue();
    if (event.target instanceof HTMLInputElement || event.target instanceof HTMLTextAreaElement) {
      return;
    }
    // Text selected by hand, in the side panel for instance, is copied as usual.
    if (value !== undefined && getSelection()?.isCollapsed !== false) {
      event.clipboardData?.setData("text/plain", value ?? "");
      event.preventDefault();
    }
  });

  return {
    show(source) {
      show(source);
      draw();
    },
    draw,
    selected: () => (selected && selected.row < (rows?.count ?? 0) ? selected : undefined),
    select,
    replace(source) {
      rows = source;
      selected = undefined;
      aside.hidden = true;
      options.onSelect?.();
      scroller.scrollTop = 0;
      draw();
    },
    sorted(column, descending) {
      rows?.columns.forEach(({ name }, index) => {
        const header = head.children[index + 1];
        const arrow = header?.querySelector(".arrow");
        if (arrow) {
          arrow.innerHTML = name === column ? icon(descending ? "down" : "up") : "";
        }
        if (name === column) {
          header?.setAttribute("aria-sort", descending ? "descending" : "ascending");
        } else {
          header?.removeAttribute("aria-sort");
        }
      });
    },
  };
}
