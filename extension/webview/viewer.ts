import type { Column, CopyRefusal, Format } from "../src/messages.ts";
import { CELLS, pastedCells, plainText } from "./copy.ts";
import { display, inCell, nameOf } from "./display.ts";
import type { Value } from "./edits.ts";
import { isClipboard, withBreaks } from "./record.ts";
import { scrollFor, visibleRows } from "./rows.ts";
import { areaOf, isIn, isOneCell, type Area, type Cell, type Selection } from "./selection.ts";
import { find, icon, keys, linkElement } from "./ui.ts";

export const ROW_HEIGHT = 24;
/** Of a row that stands as a column. */
const RECORD_WIDTH = 200;
/** Of a character, and of the space around the text of a cell. */
const CHAR = 7.3;
const PADDING = 26;
const MAC = navigator.platform.startsWith("Mac");
/** Longer texts are cut in the cells; the side panel shows them whole. */
const CELL_CHARS = 300;

/** Where a column or a cell leads. `guessed`: nothing declares it, and it must show. */
export interface Link {
  text: string;
  guessed: boolean;
}

/** What the grid shows. */
export interface Source {
  readonly columns: Column[];
  readonly count: number;
  /** What to show for `undefined`, when it is not a value left to the server. */
  readonly absent?: string | undefined;
  get(index: number): readonly Value[];
  /** Instead of the number of the row. */
  label?(index: number): string;
  /** Classes of a row and of a cell with unsaved changes. */
  rowMark?(index: number): string | undefined;
  cellMark?(index: number, column: number): string | undefined;
  /** Its text is the name of the button that follows it. */
  link?(index: number, column: number): Link | undefined;
}

interface Options {
  /** Makes the headers buttons. */
  onSort?: (column: string) => void;
  /** The last rows are on screen. */
  onEnd?: () => void;
  onSelect?: () => void;
  onFollow?: (row: number, column: number) => void;
  /** The address of a page. */
  onOpen: (url: string) => void;
  /** From the header, or with Alt+Down. */
  onFilter?: (column: number) => void;
  onRefuse?: (reason: CopyRefusal) => void;
  canEdit?: (row: number, column: number) => boolean;
  /** The user typed in a cell that cannot be edited. */
  onLocked?: () => void;
  onEdit?: (row: number, column: number, value: string) => void;
  /** Cells to write from the corner of the area. One alone is for the whole area. */
  onWrite?: (area: Area, cells: (string | null)[][]) => void;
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
  /** Says in the headers what the columns are linked to. */
  linked(linkOf: (column: string) => Link | undefined): void;
  /** Which columns can be filtered, and which ones are. */
  filters(stateOf: (column: string) => "possible" | "set" | undefined): void;
  /** How each column is shown. */
  formats(formats: (Format | undefined)[]): void;
  /** The cell that the keyboard moves. */
  selected(): Cell | undefined;
  /** The first one on screen. */
  firstRow(): number;
  area(): Area | undefined;
  /** Of more than one cell; otherwise empty. */
  describe(): string;
  select(row: number, column: number): void;
  /** Rows stand as columns. Only the drawing turns: a row stays a row for all the others. */
  transpose(on: boolean): void;
  /** Closes the panel of one value. False when it was not open. */
  hideValue(): boolean;
}

export const number = new Intl.NumberFormat("en-US");
export const plural = (count: number, noun: string): string =>
  `${number.format(count)} ${noun}${count === 1 ? "" : "s"}`;
export const duration = (ms: number): string =>
  ms < 1000 ? `${ms.toFixed(0)} ms` : `${(ms / 1000).toFixed(1)} s`;

/** Alt and AltGr write characters too. */
const types = (event: KeyboardEvent): boolean =>
  (event.key.length === 1 || event.key === "Dead") &&
  !event.metaKey &&
  (!event.ctrlKey || event.getModifierState("AltGraph"));

/** Database content only ever goes through `textContent`: it cannot become markup. */
function cell(className: string, text: string): HTMLElement {
  const element = document.createElement("div");
  element.className = className;
  element.textContent = text;
  return element;
}

/** Numbers line up on the right. Not those that start with 0: a code, a phone number. */
const NUMBER = /^(-?(0|[1-9]\d*)(\.\d+)?|nan|-?inf(inity)?)$/i;

/** Fills `main` with a grid that only draws the visible rows, and a side panel for long values. */
export function createViewer(main: HTMLElement, options: Options): Viewer {
  main.innerHTML = `
  <div class="scroller" role="grid" aria-label="Results" aria-readonly="true" aria-multiselectable="true" tabindex="0"
    data-vscode-context='{"webviewSection":"grid","preventDefaultContextMenuItems":true}' hidden>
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
  const text = (value: Value): string =>
    value ?? (value === null ? "NULL" : (rows?.absent ?? "DEFAULT"));
  /** One per column, at the top or at the start of its line. */
  let headers: HTMLElement[] = [];
  let transposed = false;
  let widths: number[] = [];
  let numeric: boolean[] = [];
  let formats: (Format | undefined)[] = [];
  let links: (Link | undefined)[] = [];
  /** Width of the row numbers, or of the names of the columns when they are on the side. */
  let corner = 0;
  let selection: Selection | undefined;
  /** What the pointer selects while its button is down. */
  let dragging: "cells" | "rows" | undefined;

  const area = (): Area | undefined =>
    areaOf(selection, rows?.count ?? 0, rows?.columns.length ?? 0);

  const firstRows = (): (readonly Value[])[] =>
    Array.from({ length: Math.min(rows?.count ?? 0, 50) }, (_, i) => rows?.get(i) ?? []);

  /** What stands next to the name of a column. */
  function typeOf(column: number): string {
    const format = formats[column];
    const type = rows?.columns[column]?.typeName ?? "";
    return format ? `${type} · ${nameOf(format)}` : type;
  }

  /** In characters. */
  function headerLength(column: number): number {
    const name = rows?.columns[column]?.name ?? "";
    const buttons = (options.onSort ? 4 : 2) + (options.onFilter ? 3 : 0);
    return name.length + typeOf(column).length + buttons;
  }

  function widthOf(column: number, sample: (readonly Value[])[]): number {
    const lengths = sample.map((row) => inCell(row[column] ?? "NULL", formats[column]).length);
    const chars = Math.max(headerLength(column), ...lengths);
    return Math.min(Math.max(chars * CHAR + PADDING, 64), 360);
  }

  function showType(column: number): void {
    const header = headers[column];
    const small = header?.querySelector("small");
    if (header && small) {
      const link = links[column];
      small.textContent = typeOf(column);
      header.title = `${rows?.columns[column]?.name ?? ""} (${typeOf(column)})${link ? `\n${link.text}` : ""}`;
    }
  }

  /** Columns are sized after the first rows. */
  function show(source: Source | undefined): void {
    rows = source;
    selection = undefined;
    aside.hidden = true;
    options.onSelect?.();
    scroller.hidden = !rows?.columns.length;
    head.replaceChildren();
    headers = [];
    if (!rows?.columns.length) {
      return;
    }
    const { columns } = rows;
    const sample = firstRows();
    formats = [];
    links = [];
    widths = columns.map((_, column) => widthOf(column, sample));
    numeric = columns.map((_, column) => {
      const values = sample.flatMap((row) => row[column] ?? []);
      return values.length > 0 && values.every((value) => NUMBER.test(value));
    });
    columns.forEach(({ name }, column) => {
      const header = cell(numeric[column] ? "th number" : "th", "");
      const label = document.createElement(options.onSort ? "button" : "span");
      label.className = "name";
      label.textContent = name;
      if (options.onSort) {
        label.addEventListener("click", () => options.onSort?.(name));
      }
      header.dataset["column"] = String(column);
      const type = document.createElement("small");
      const link = document.createElement("span");
      link.className = "link";
      const arrow = document.createElement("span");
      arrow.className = "arrow";
      const grip = document.createElement("i");
      grip.addEventListener("pointerdown", (event) => {
        resize(event, column);
      });
      header.append(label, link, arrow, type, grip);
      if (options.onFilter) {
        // Alt+Down does the same from the keyboard.
        const funnel = document.createElement("button");
        funnel.className = "funnel quiet square";
        funnel.tabIndex = -1;
        funnel.hidden = true;
        funnel.addEventListener("click", () => options.onFilter?.(column));
        header.insertBefore(funnel, grip);
      }
      headers.push(header);
      showType(column);
    });
    turn();
  }

  /** Puts the names of the columns where they go. */
  function turn(): void {
    scroller.classList.toggle("transposed", transposed);
    const all = cell("th corner", "");
    all.title = "Select all";
    for (const header of headers) {
      header.setAttribute("role", transposed ? "rowheader" : "columnheader");
    }
    head.replaceChildren(all, ...(transposed ? [] : headers));
    body.replaceChildren();
    space.style.width = "";
    corner = 0;
    scroller.scrollTo(0, 0);
    showWidths();
  }

  function showWidths(): void {
    if (transposed) {
      const longest = Math.max(...headers.map((_, column) => headerLength(column)));
      corner = Math.min(Math.max(longest * CHAR + PADDING, 100), 300);
      return;
    }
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

  const viewHeight = (): number => scroller.clientHeight - head.offsetHeight;
  /** For the rows, when they stand as columns. */
  const viewWidth = (): number => scroller.clientWidth - corner;

  function markHeaders(): void {
    const chosen = area();
    headers.forEach((header, column) => {
      const several = chosen !== undefined && !isOneCell(chosen);
      header.classList.toggle("chosen", several && isIn(chosen, chosen.top, column));
    });
  }

  /** The number of a row, or what stands for it. */
  function labelOf(source: Source, index: number, className: string, role: string): HTMLElement {
    const label = cell(className, source.label?.(index) ?? number.format(index + 1));
    const chosen = area();
    label.setAttribute("role", role);
    label.dataset["row"] = String(index);
    label.classList.toggle(
      "chosen",
      chosen !== undefined && !isOneCell(chosen) && isIn(chosen, index, chosen.left),
    );
    return label;
  }

  function cellOf(source: Source, index: number, column: number, value: Value): HTMLElement {
    const format = formats[column];
    const shown = value == null ? text(value) : inCell(value, format);
    const element = cell(value == null ? "null" : "", shown.slice(0, CELL_CHARS));
    if (value != null && shown !== value) {
      // The text of the server is never far.
      element.title = value.slice(0, CELL_CHARS);
    }
    element.classList.add(...(source.cellMark?.(index, column)?.split(" ") ?? []));
    element.classList.toggle("number", numeric[column] ?? false);
    element.setAttribute("role", "gridcell");
    element.dataset["row"] = String(index);
    element.dataset["column"] = String(column);
    const chosen = area();
    const focus = selection?.focus;
    const inside = isIn(chosen, index, column);
    element.setAttribute("aria-selected", String(inside));
    element.classList.toggle("in", inside && !!chosen && !isOneCell(chosen));
    if (focus?.row === index && focus.column === column) {
      element.id = "selected";
    }
    const link = source.link?.(index, column);
    if (link) {
      // F12 does the same from the keyboard.
      const go = document.createElement("button");
      go.className = "go quiet square";
      go.tabIndex = -1;
      go.title = go.ariaLabel = link.text;
      go.innerHTML = icon(link.guessed ? "guess" : "go");
      element.append(go);
    } else if (value != null && format === "link") {
      // The panel of the value has it too, for the keyboard.
      const url = display(value, format);
      if (url !== undefined) {
        const page = document.createElement("button");
        page.className = "go out quiet square";
        page.tabIndex = -1;
        page.title = page.ariaLabel = `Open ${url}`;
        page.innerHTML = icon("external");
        element.append(page);
      }
    }
    return element;
  }

  /** One line per column, with the rows that are on screen. */
  function drawRecords(source: Source): void {
    const view = visibleRows(source.count, RECORD_WIDTH, scroller.scrollLeft, viewWidth());
    const shown = Array.from({ length: view.last - view.first }, (_, at) => view.first + at);
    const records = shown.map((index) => source.get(index));
    // The rows before those on screen are an empty column.
    scroller.style.setProperty(
      "--columns",
      `${corner.toFixed(0)}px ${String(view.top)}px repeat(${String(shown.length)}, ${String(RECORD_WIDTH)}px)`,
    );
    space.style.width = `${String(corner + view.height)}px`;
    space.style.height = `${String(headers.length * ROW_HEIGHT)}px`;
    body.style.transform = "";
    scroller.setAttribute("aria-rowcount", String(headers.length));
    scroller.setAttribute("aria-colcount", String(source.count));
    markHeaders();
    const place = (element: HTMLElement, at: number): HTMLElement => {
      element.style.gridColumn = String(at + 3);
      element.setAttribute("aria-colindex", String((shown[at] ?? 0) + 1));
      element.classList.add(...(source.rowMark?.(shown[at] ?? 0)?.split(" ") ?? []));
      return element;
    };
    const labels = shown.map((index, at) =>
      place(labelOf(source, index, "label", "columnheader"), at),
    );
    head.replaceChildren(...[...head.children].slice(0, 1), ...labels);
    // The keyboard may be on the name of a column, which moves to a new line.
    const active = document.activeElement;
    body.replaceChildren(
      ...headers.map((header, column) => {
        const line = cell(column % 2 ? "row odd" : "row", "");
        line.setAttribute("role", "row");
        line.setAttribute("aria-rowindex", String(column + 1));
        line.classList.toggle("current", selection?.focus.column === column);
        line.append(
          header,
          ...shown.map((index, at) =>
            place(cellOf(source, index, column, records[at]?.[column]), at),
          ),
        );
        return line;
      }),
    );
    if (
      active instanceof HTMLElement &&
      active !== document.activeElement &&
      body.contains(active)
    ) {
      active.focus({ preventScroll: true });
    }
    if (view.last >= source.count) {
      options.onEnd?.();
    }
  }

  // ponytail: draws every column of the visible rows; draw only the visible ones if results with
  // hundreds of columns feel slow.
  function drawRows(): void {
    if (!rows?.columns.length) {
      return;
    }
    if (transposed) {
      drawRecords(rows);
      return;
    }
    const view = visibleRows(rows.count, ROW_HEIGHT, scroller.scrollTop, viewHeight());
    space.style.height = `${String(view.height)}px`;
    body.style.transform = `translateY(${String(view.top)}px)`;
    scroller.setAttribute("aria-rowcount", String(rows.count));
    scroller.setAttribute("aria-colcount", String(rows.columns.length));
    const digits = Math.max(3, number.format(rows.count).length);
    if (corner !== digits * CHAR + PADDING) {
      corner = digits * CHAR + PADDING;
      showWidths();
    }
    const source = rows;
    const lines: HTMLElement[] = [];
    markHeaders();
    for (let index = view.first; index < view.last; index++) {
      const line = cell(index % 2 ? "row odd" : "row", "");
      line.setAttribute("role", "row");
      line.setAttribute("aria-rowindex", String(index + 1));
      line.classList.add(...(rows.rowMark?.(index)?.split(" ") ?? []));
      line.classList.toggle("current", selection?.focus.row === index);
      line.append(labelOf(rows, index, "corner", "rowheader"));
      line.append(
        ...source.get(index).map((value, column) => cellOf(source, index, column, value)),
      );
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

  /** Scrolls to a cell. A side that is selected whole stays where it is on screen. */
  function reveal(row: number, column: number, whole?: Selection["whole"]): void {
    const count = rows?.count ?? 0;
    const allRows = whole === "columns" || whole === "all";
    const allColumns = whole === "rows" || whole === "all";
    const { scrollTop, scrollLeft } = scroller;
    if (transposed) {
      if (!allRows) {
        scroller.scrollLeft = scrollFor(row, count, RECORD_WIDTH, scrollLeft, viewWidth());
      }
      if (!allColumns) {
        const { length } = headers;
        scroller.scrollTop = scrollFor(column, length, ROW_HEIGHT, scrollTop, viewHeight());
      }
      return;
    }
    if (!allRows) {
      scroller.scrollTop = scrollFor(row, count, ROW_HEIGHT, scrollTop, viewHeight());
    }
    const left = widths.slice(0, column).reduce((sum, width) => sum + width, 0);
    const right = left + (widths[column] ?? 0) + corner;
    if (!allColumns && left < scrollLeft) {
      scroller.scrollLeft = left;
    } else if (!allColumns && right > scrollLeft + scroller.clientWidth) {
      scroller.scrollLeft = right - scroller.clientWidth;
    }
  }

  /** `extend`: from the cell where the selection began. */
  function select(row: number, column: number, extend = false, whole?: Selection["whole"]): void {
    if (!rows?.count) {
      return;
    }
    row = Math.max(0, Math.min(row, rows.count - 1));
    column = Math.max(0, Math.min(column, rows.columns.length - 1));
    const focus = { row, column };
    const anchor = extend && selection ? selection.anchor : focus;
    selection = { focus, anchor, ...(whole && { whole }) };
    scroller.setAttribute("aria-activedescendant", "selected");

    reveal(row, column, whole);
    if (!aside.hidden) {
      showValue();
    }
    options.onSelect?.();
    draw();
  }

  function selectedValue(): Value {
    const focus = selection?.focus;
    return focus && rows?.get(focus.row)[focus.column];
  }

  /**
   * Edits the selected cell in place, or shows it when it cannot be. `typing`: the key being
   * pressed takes the place of the value.
   */
  function edit(typing = false): void {
    if (!selection || !options.canEdit?.(selection.focus.row, selection.focus.column)) {
      if (typing) {
        options.onLocked?.();
      } else {
        showValue();
      }
      return;
    }
    const { row, column } = selection.focus;
    const before = selectedValue();
    // Not an input: it would drop the line breaks.
    const editor = document.createElement("textarea");
    editor.className = numeric[column] && !transposed ? "editor number" : "editor";
    editor.setAttribute("aria-label", rows?.columns[column]?.name ?? "");
    // The usual menu of a text, instead of the one of the grid.
    editor.dataset["vscodeContext"] =
      '{"webviewSection":"editor","preventDefaultContextMenuItems":false}';
    editor.placeholder = before == null ? text(before) : "";
    editor.value = before ?? "";
    const shown = editor.value;
    const left = transposed
      ? corner + row * RECORD_WIDTH
      : widths.slice(0, column).reduce((sum, width) => sum + width, corner);
    const line = transposed ? column : row;
    const width = transposed ? RECORD_WIDTH : (widths[column] ?? 0);
    const lines = Math.min(shown.split("\n").length, 8);
    if (typing) {
      editor.value = "";
    }
    // A dead key alone types nothing, and must not empty the cell.
    let touched = false;
    editor.addEventListener("input", () => {
      touched = true;
    });
    editor.style.left = `${String(left)}px`;
    editor.style.top = `${String(head.offsetHeight + line * ROW_HEIGHT)}px`;
    editor.style.width = `${String(Math.max(width, lines > 1 ? 300 : 120))}px`;
    editor.style.height = `${String(lines * ROW_HEIGHT)}px`;
    let open = true;
    const close = (save: boolean): void => {
      if (!open) {
        return;
      }
      open = false;
      const { value } = editor;
      editor.remove();
      if (save && touched && value !== shown) {
        options.onEdit?.(row, column, withBreaks(before, value));
      }
    };
    editor.addEventListener("blur", () => {
      close(true);
    });
    editor.addEventListener("keydown", (event) => {
      if (!isClipboard(event)) {
        event.stopPropagation();
      }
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
    if (!selection) {
      return;
    }
    const { column } = selection.focus;
    const format = formats[column];
    find("aside strong").textContent = rows?.columns[column]?.name ?? "";
    find("aside small").textContent = typeOf(column);
    const box = find(".value");
    // An empty text would look like a broken panel.
    box.textContent = value === "" ? "Empty text" : text(value);
    if (value && format === "json") {
      box.textContent = display(value, format) ?? value;
    } else if (value && format === "link") {
      const url = display(value, format);
      if (url !== undefined) {
        box.replaceChildren(linkElement(url, options.onOpen, value));
      }
    }
    box.classList.toggle("null", !value);
    aside.hidden = false;
  }

  find(".close").addEventListener("click", () => {
    aside.hidden = true;
    scroller.focus();
  });
  scroller.addEventListener("scroll", draw);
  new ResizeObserver(draw).observe(scroller);
  /** Without a column on the number of a row. */
  function cellAt(event: MouseEvent): { row: number; column: number | undefined } | undefined {
    const { row, column } = (event.target as HTMLElement).dataset;
    return row === undefined
      ? undefined
      : { row: Number(row), column: column === undefined ? undefined : Number(column) };
  }
  /** On screen now. */
  function firstRow(): number {
    const count = rows?.count ?? 0;
    return transposed
      ? visibleRows(count, RECORD_WIDTH, scroller.scrollLeft, viewWidth()).first
      : visibleRows(count, ROW_HEIGHT, scroller.scrollTop, viewHeight()).first;
  }
  scroller.addEventListener("click", (event) => {
    const target = event.target as HTMLElement;
    const header = target.closest<HTMLElement>(".th");
    // The name sorts, and the edge resizes.
    if (!header || target.closest("button, i")) {
      return;
    }
    const { column } = header.dataset;
    const extend = event.shiftKey && selection?.whole === "columns";
    select(firstRow(), Number(column ?? 0), extend, column === undefined ? "all" : "columns");
    scroller.focus();
  });
  scroller.addEventListener("keydown", (event) => {
    if (options.onFilter && event.altKey && event.key === "ArrowDown") {
      const header = (event.target as HTMLElement).closest<HTMLElement>(".th");
      const column = header ? Number(header.dataset["column"]) : selection?.focus.column;
      // Or the selection would also move.
      event.stopImmediatePropagation();
      event.preventDefault();
      if (column !== undefined) {
        options.onFilter(column);
      }
    }
  });
  scroller.addEventListener("mouseover", (event) => {
    if (!(event.buttons & 1)) {
      dragging = undefined;
    }
    const at = dragging && cellAt(event);
    const focus = selection?.focus;
    if (!at || !focus) {
      return;
    }
    const column = dragging === "rows" ? focus.column : (at.column ?? 0);
    if (at.row !== focus.row || column !== focus.column) {
      select(at.row, column, true, dragging === "rows" ? "rows" : undefined);
    }
  });
  body.addEventListener("click", (event) => {
    const go = (event.target as HTMLElement).closest(".go");
    const link = go?.parentElement;
    if (link) {
      const [row, column] = [Number(link.dataset["row"]), Number(link.dataset["column"])];
      select(row, column);
      if (go.classList.contains("out")) {
        const url = display(selectedValue() ?? "", "link");
        if (url !== undefined) {
          options.onOpen(url);
        }
      } else {
        options.onFollow?.(row, column);
      }
    }
  });
  scroller.addEventListener("mousedown", (event) => {
    if ((event.target as HTMLElement).closest(".go")) {
      // The keyboard stays in the grid.
      event.preventDefault();
      return;
    }
    const at = cellAt(event);
    if (!at) {
      return;
    }
    const { row, column } = at;
    const whole = column === undefined ? "rows" : undefined;
    // The menu is for what is selected, or for what is under the pointer.
    if (event.button !== 0 || (event.ctrlKey && MAC)) {
      if (!isIn(area(), row, column ?? 0)) {
        select(row, column ?? 0, false, whole);
      }
      return;
    }
    dragging = whole ?? "cells";
    if (column === undefined) {
      const extend = event.shiftKey && selection?.whole === "rows";
      select(row, selection?.focus.column ?? 0, extend, whole);
      return;
    }
    select(row, column, event.shiftKey);
    // Not `dblclick`: the first click draws the cells again, and the browser then sees two
    // clicks on different elements.
    if (event.detail === 2 && !event.shiftKey) {
      // Or the focus would leave the editor at once.
      event.preventDefault();
      edit();
    }
  });
  scroller.addEventListener("keydown", (event) => {
    if (event.target !== scroller) {
      return; // A header button.
    }
    const { row, column } = selection?.focus ?? { row: 0, column: 0 };
    const whole = selection?.whole;
    const page = Math.floor(scroller.clientHeight / ROW_HEIGHT) - 2;
    const jump = event.metaKey || event.ctrlKey;
    // As it is on screen: a line is a column when the grid is transposed.
    const [line, across] = transposed ? [column, row] : [row, column];
    const lastLine = transposed ? headers.length - 1 : (rows?.count ?? 1) - 1;
    const moves: Record<string, [number, number]> = {
      ArrowUp: [jump ? 0 : line - 1, across],
      ArrowDown: [jump ? lastLine : line + 1, across],
      ArrowLeft: [line, across - 1],
      ArrowRight: [line, across + 1],
      PageUp: [line - page, across],
      PageDown: [line + page, across],
      Home: [line, 0],
      End: [line, Infinity],
    };
    const move = moves[event.key];
    if (move) {
      event.preventDefault();
      const [toRow, toColumn] = transposed ? [move[1], move[0]] : move;
      select(
        toRow,
        toColumn,
        event.shiftKey,
        event.shiftKey && whole !== "all" ? whole : undefined,
      );
    } else if (jump && event.key.toLowerCase() === "a") {
      event.preventDefault();
      select(firstRow(), column, false, "all");
    } else if (event.key === " " && (event.shiftKey || event.ctrlKey)) {
      event.preventDefault();
      select(row, column, false, event.shiftKey ? "rows" : "columns");
    } else if (event.key === "Enter" || event.key === "F2") {
      event.preventDefault();
      edit();
    } else if (event.key === " ") {
      event.preventDefault();
      showValue();
    } else if (event.key === "Escape") {
      if (aside.hidden && selection) {
        select(row, column);
      }
      aside.hidden = true;
    } else if ((event.key === "Delete" || event.key === "Backspace") && !jump && !event.altKey) {
      const chosen = area();
      if (chosen && options.onWrite) {
        event.preventDefault();
        options.onWrite(chosen, [[null]]);
      }
    } else if (types(event)) {
      // The browser then writes the key in the editor, accents included.
      edit(true);
    }
  });
  // VS Code gives the focus back to the page, not to what had it.
  window.addEventListener("focus", () => {
    if (document.activeElement === document.body) {
      scroller.focus({ preventScroll: true });
    }
  });
  // It also turns "select all" into a selection of the text around the grid.
  document.addEventListener("selectionchange", () => {
    if (document.activeElement === scroller) {
      getSelection()?.removeAllRanges();
    }
  });
  document.addEventListener("copy", (event) => {
    if (event.target instanceof HTMLInputElement || event.target instanceof HTMLTextAreaElement) {
      return;
    }
    // Text selected by hand, in the side panel for instance, is copied as usual.
    const chosen = area();
    if (!rows || !chosen || getSelection()?.isCollapsed === false) {
      return;
    }
    event.preventDefault();
    const copied = plainText(rows, chosen);
    if (typeof copied === "string") {
      options.onRefuse?.(copied);
    } else {
      event.clipboardData?.setData("text/plain", copied.text);
      event.clipboardData?.setData(CELLS, JSON.stringify(copied.rows));
    }
  });
  // An open editor has the focus, and pastes by itself.
  document.addEventListener("paste", (event) => {
    const chosen = area();
    const data = event.clipboardData;
    if (document.activeElement !== scroller || !chosen || !data || !options.onWrite) {
      return;
    }
    event.preventDefault();
    const cells = pastedCells(data.getData(CELLS), data.getData("text/plain"));
    if (cells.length > 0) {
      options.onWrite(chosen, cells);
    }
  });

  return {
    show(source) {
      show(source);
      draw();
    },
    draw,
    selected: () =>
      selection && selection.focus.row < (rows?.count ?? 0) ? selection.focus : undefined,
    firstRow,
    area,
    describe() {
      const chosen = area();
      if (!chosen || isOneCell(chosen)) {
        return "";
      }
      const { top, bottom, left, right } = chosen;
      return `${plural(bottom - top + 1, "row")} × ${plural(right - left + 1, "column")} selected`;
    },
    select(row, column) {
      select(row, column);
    },
    transpose(on) {
      transposed = on;
      turn();
      if (selection) {
        reveal(selection.focus.row, selection.focus.column);
      }
      draw();
    },
    hideValue() {
      const shown = !aside.hidden;
      aside.hidden = true;
      return shown;
    },
    replace(source) {
      rows = source;
      selection = undefined;
      aside.hidden = true;
      options.onSelect?.();
      if (transposed) {
        scroller.scrollLeft = 0;
      } else {
        scroller.scrollTop = 0;
      }
      draw();
    },
    formats(next) {
      const before = formats;
      formats = next;
      const sample = firstRows();
      next.forEach((format, column) => {
        if (format !== before[column]) {
          showType(column);
          widths[column] = Math.max(widths[column] ?? 0, widthOf(column, sample));
        }
      });
      showWidths();
      if (!aside.hidden) {
        showValue();
      }
      draw();
    },
    linked(linkOf) {
      rows?.columns.forEach(({ name }, index) => {
        const mark = headers[index]?.querySelector(".link");
        const link = linkOf(name);
        links[index] = link;
        if (mark) {
          showType(index);
          mark.innerHTML = link ? icon(link.guessed ? "guess" : "references") : "";
        }
      });
    },
    filters(stateOf) {
      rows?.columns.forEach(({ name }, index) => {
        const funnel = headers[index]?.querySelector<HTMLElement>(".funnel");
        if (funnel) {
          const state = stateOf(name);
          funnel.hidden = !state;
          funnel.classList.toggle("on", state === "set");
          funnel.innerHTML = icon(state === "set" ? "filtered" : "filter");
          funnel.title = `${state === "set" ? "Change the filter of" : "Filter"} ${name} (${keys("⌥↓", "Alt+Down")})`;
          funnel.ariaLabel = `${state === "set" ? "Change the filter of" : "Filter"} ${name}`;
        }
      });
    },
    sorted(column, descending) {
      rows?.columns.forEach(({ name }, index) => {
        const header = headers[index];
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
