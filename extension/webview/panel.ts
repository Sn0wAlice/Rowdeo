import type { JsonRequest, PlacesRequest, RowPlaces, RowsJson } from "../src/messages.ts";
import { copyRequest } from "./copy.ts";
import type { Value } from "./edits.ts";
import { createMap, type Map } from "./map.ts";
import { fieldsOf, isClipboard, onlyObject, withBreaks, type Field } from "./record.ts";
import { icon, keys } from "./ui.ts";
import { number, plural, type Source, type Viewer } from "./viewer.ts";

/** Reading more rows at each move in the grid would be felt. */
const MAX_ROWS = 10_000;
/** Longer texts are cut until asked for: a field is laid out whole. */
const MAX_CHARS = 20_000;
const MAX_JSON = 1_000_000;

interface Options {
  source: () => Source | undefined;
  viewer: Viewer;
  /** Opens and closes the panel. */
  button: HTMLButtonElement;
  /** The answers come back to `showJson` and `showPlaces`. */
  ask: (request: JsonRequest | PlacesRequest) => void;
  /** Rows are known here by an id that a new row does not change. */
  edit?: {
    idOf: (row: number) => number;
    canEdit: (id: number, column: number) => boolean;
    set: (ids: number[], column: number, value: Value) => void;
  };
}

export interface Panel {
  /** After a change of the selection, of the rows or of what can be edited. */
  draw(): void;
  showJson(answer: RowsJson): void;
  showPlaces(answer: RowPlaces): void;
}

interface Entry {
  box: HTMLElement;
  input: HTMLTextAreaElement;
  setNull: HTMLButtonElement;
  setDefault: HTMLButtonElement;
  showAll: HTMLButtonElement;
  map: Map;
  field: Field;
  /** The text the input was given: anything else was typed. */
  shown: string;
  /** The browser holds what was typed, and could undo it. */
  typed: boolean;
}

export const ROW_KEYS = keys("⇧Enter", "Shift+Enter");

/** Adds to `host` a side panel with the selected row as a form or as JSON. */
export function createPanel(host: HTMLElement, options: Options): Panel {
  const { viewer, edit } = options;
  const panel = document.createElement("aside");
  panel.className = "record";
  panel.ariaLabel = "Row";
  panel.hidden = true;
  const [previousKeys, nextKeys] = [keys("⌥↑", "Alt+Up"), keys("⌥↓", "Alt+Down")];
  panel.innerHTML = `
  <div>
    <strong aria-live="polite"></strong>
    <button class="previous quiet square" aria-label="Previous Row" title="Previous Row (${previousKeys})">${icon("up")}</button>
    <button class="next quiet square" aria-label="Next Row" title="Next Row (${nextKeys})">${icon("down")}</button>
    <span class="looks" role="group" aria-label="Show as">
      <button class="as-form quiet" aria-pressed="true">Form</button>
      <button class="as-json quiet" aria-pressed="false">JSON</button>
    </span>
    <button class="close quiet square" aria-label="Close" title="Close (Escape)">${icon("close")}</button>
  </div>
  <p class="about"></p>
  <div class="entries"></div>
  <div class="value json" tabindex="0" role="region" aria-label="JSON"></div>`;
  host.append(panel);
  const part = <T extends HTMLElement>(selector: string): T => {
    const found = panel.querySelector<T>(selector);
    if (!found) {
      throw new Error(`no ${selector}`);
    }
    return found;
  };
  const title = part("strong");
  const previous = part<HTMLButtonElement>(".previous");
  const next = part<HTMLButtonElement>(".next");
  const asForm = part(".as-form");
  const asJson = part(".as-json");
  const about = part(".about");
  const list = part(".entries");
  const json = part(".json");
  const { button } = options;

  let look: "form" | "json" = "form";
  let entries: Entry[] = [];
  /** The columns that `entries` were made for. */
  let made = "";
  /** The rows on screen, which is where typed values go. */
  let ids: number[] = [];
  /** Columns whose long text was asked for, in these rows. */
  let whole = new Set<number>();
  let asked = "";
  let request = 0;
  /** The columns whose type holds places: the driver knows, so it is asked once. */
  let placed: number[] | undefined;
  let askedPlaces = "";
  let placesRequest = 0;

  const grid = (): HTMLElement | null => host.querySelector(".scroller");

  /** Hands over what was typed in a field. */
  function keep(column: number): void {
    const entry = entries[column];
    if (!entry || entry.input.readOnly || entry.input.value === entry.shown) {
      return;
    }
    entry.shown = entry.input.value;
    edit?.set(ids, column, withBreaks(entry.field.value, entry.shown));
  }

  function set(column: number, value: Value): void {
    const entry = entries[column];
    if (entry) {
      entry.shown = entry.input.value;
      edit?.set(ids, column, value);
      // The button that was used may go away.
      entry.input.focus();
    }
  }

  function action(text: string, label: string, run: () => void): HTMLButtonElement {
    const made = document.createElement("button");
    made.type = "button";
    made.className = "quiet";
    made.textContent = text;
    made.ariaLabel = made.title = label;
    made.addEventListener("click", run);
    return made;
  }

  function makeInput(column: number): HTMLTextAreaElement {
    const input = document.createElement("textarea");
    input.id = `entry-${String(column)}`;
    input.rows = 1;
    input.spellcheck = false;
    input.addEventListener("input", () => {
      const entry = entries[column];
      if (entry) {
        entry.typed = true;
      }
    });
    input.addEventListener("change", () => {
      keep(column);
    });
    // The cell is selected too: the tools above the grid act on it.
    input.addEventListener("focus", () => {
      const at = viewer.selected();
      if (at && ids.length === 1 && at.column !== column) {
        viewer.select(at.row, column);
      }
    });
    input.addEventListener("keydown", (event) => {
      const entry = entries[column];
      // Undo is the one of the text while there is something typed, then the one of the table.
      const undo = event.key.toLowerCase() === "z" && input.value === entry?.shown;
      if (!event.altKey && !undo && !isClipboard(event)) {
        event.stopPropagation();
      }
      if (event.isComposing) {
        return;
      }
      if (event.key === "Enter" && !event.shiftKey && !event.altKey) {
        event.preventDefault();
        keep(column);
      } else if (event.key === "Escape") {
        event.preventDefault();
        event.stopPropagation();
        if (entry && input.value !== entry.shown) {
          input.value = entry.shown;
          forget();
        } else {
          grid()?.focus();
        }
      }
    });
    return input;
  }

  /**
   * An input without the history of the last one. VS Code also runs the undo of the browser, which
   * would bring back in this row what was typed in another.
   */
  function renew(entry: Entry, column: number): void {
    const before = entry.input;
    const focused = document.activeElement === before;
    const input = makeInput(column);
    input.value = before.value;
    input.placeholder = before.placeholder;
    input.className = before.className;
    input.setSelectionRange(before.selectionStart, before.selectionEnd);
    entry.input = input;
    entry.typed = false;
    before.replaceWith(input);
    if (focused) {
      input.focus({ preventScroll: true });
    }
  }

  function forget(): void {
    entries.forEach((entry, column) => {
      if (entry.typed && entry.input.value === entry.shown) {
        renew(entry, column);
      }
    });
  }

  /** Database content only ever goes through `textContent` and `value`. */
  function makeEntries(columns: Source["columns"]): void {
    entries = columns.map(({ name, typeName }, column) => {
      const box = document.createElement("div");
      box.className = "entry";
      const input = makeInput(column);
      const label = document.createElement("label");
      label.htmlFor = input.id;
      const type = document.createElement("small");
      type.textContent = typeName;
      label.append(name, " ", type);
      label.title = `${name} (${typeName})`;
      const setNull = action("NULL", `Set ${name} to NULL`, () => {
        set(column, null);
      });
      const absent = options.source()?.absent !== undefined;
      const [leave, what] = absent
        ? ["Leave Out", `Leave ${name} out of the new document`]
        : ["DEFAULT", `Leave ${name} to the server`];
      const setDefault = action(leave, what, () => {
        set(column, undefined);
      });
      const showAll = action("Show All", `Show the whole text of ${name}`, () => {
        whole.add(column);
        entries[column]?.input.focus();
        render();
      });
      showAll.classList.add("show-all");
      const map = createMap(name);
      box.append(label, setNull, setDefault, showAll, input, map.element);
      const field = { value: undefined, mixed: false };
      return { box, input, setNull, setDefault, showAll, map, field, shown: "", typed: false };
    });
    list.replaceChildren(...entries.map(({ box }) => box));
    placed = undefined;
    askedPlaces = "";
    options.ask({
      type: "places",
      id: ++placesRequest,
      columns,
      row: columns.map(() => null),
    });
  }

  function fill(entry: Entry, column: number, field: Field, editable: boolean): void {
    const { value, mixed } = field;
    const text = value ?? "";
    const cut = text.length > MAX_CHARS && !whole.has(column);
    const shown = cut ? `${text.slice(0, MAX_CHARS)}…` : text;
    const same = entry.field.value === value && entry.field.mixed === mixed;
    // Setting it would move the cursor, and lose what is being typed.
    if (!same || entry.input.value === entry.shown) {
      if (entry.typed) {
        renew(entry, column);
      }
      const { input } = entry;
      if (input.value !== shown.replaceAll(/\r\n?/g, "\n")) {
        input.value = shown;
      }
      entry.shown = input.value;
    }
    const { input } = entry;
    entry.field = field;
    input.readOnly = !editable || cut;
    const nothing =
      value === null
        ? "NULL"
        : value === undefined
          ? (options.source()?.absent ?? "DEFAULT")
          : "Empty text";
    input.placeholder = mixed ? "Different values" : nothing;
    entry.showAll.hidden = !cut;
    entry.setNull.hidden = !editable || value === null;
    entry.setDefault.hidden =
      !editable || !ids.every((id) => id < 0) || (value === undefined && !mixed);
  }

  /** Instead of the row. */
  function say(text: string): void {
    ids = [];
    entries.forEach((entry) => (entry.shown = entry.input.value));
    forget();
    title.textContent = "Row";
    about.textContent = text;
    previous.disabled = next.disabled = true;
    list.hidden = json.hidden = true;
  }

  function render(): void {
    if (panel.hidden) {
      return;
    }
    const source = options.source();
    const area = viewer.area();
    const at = viewer.selected();
    if (!source || !area || !at) {
      say("Select a row to see it here.");
      return;
    }
    const { top, bottom } = area;
    const count = bottom - top + 1;
    if (count > MAX_ROWS) {
      say(`Select at most ${plural(MAX_ROWS, "row")} to see them together.`);
      return;
    }
    const indexes = Array.from({ length: count }, (_, i) => top + i);
    const now = indexes.map((index) => edit?.idOf(index) ?? index);
    if (now.length !== ids.length || now.some((id, i) => id !== ids[i])) {
      // What was typed belongs to the rows that were on screen.
      entries.forEach((_, column) => {
        keep(column);
      });
      ids = now;
      whole = new Set();
      entries.forEach((entry) => (entry.shown = entry.input.value));
    }
    const label = source.label?.(top) ?? number.format(top + 1);
    title.textContent =
      count > 1 ? plural(count, "row") : label === "new" ? "New row" : `Row ${label}`;
    showMoves(count > 1 || top === 0, count > 1 || top === source.count - 1);
    const canEdit = (column: number): boolean =>
      edit !== undefined && ids.every((id) => edit.canEdit(id, column));
    const editable = source.columns.some((_, column) => canEdit(column));
    const deleted = indexes.some((index) => source.rowMark?.(index) === "deleted");
    about.textContent = deleted
      ? `${count > 1 ? "Some of these rows" : "This row"} will be deleted when you save.`
      : count === 1
        ? ""
        : editable
          ? `A value you enter goes in all ${plural(count, "row")}.`
          : "Only the values they have in common are shown.";
    asForm.ariaPressed = String(look === "form");
    asJson.ariaPressed = String(look === "json");
    list.hidden = look !== "form";
    json.hidden = look !== "json";
    if (look === "json") {
      forget();
      askJson(source, top, bottom);
      return;
    }
    const columns = JSON.stringify(source.columns);
    if (made !== columns) {
      made = columns;
      makeEntries(source.columns);
    }
    const rows = indexes.map((index) => source.get(index));
    fieldsOf(rows, entries.length).forEach((field, column) => {
      const entry = entries[column];
      if (entry) {
        fill(entry, column, field, canEdit(column));
        const updated = indexes.some((index) => source.cellMark?.(index, column) !== undefined);
        entry.input.classList.toggle("updated", updated);
        const current = column === at.column && count === 1;
        if (current && !entry.box.classList.contains("current")) {
          entry.box.scrollIntoView({ block: "nearest" });
        }
        entry.box.classList.toggle("current", current);
      }
    });
    askPlaces(source.columns);
  }

  /** The focus would be lost with a button that stops working. */
  function showMoves(first: boolean, last: boolean): void {
    const focused = document.activeElement;
    previous.disabled = first;
    next.disabled = last;
    if (focused === previous && first) {
      (last ? asForm : next).focus();
    } else if (focused === next && last) {
      (first ? asForm : previous).focus();
    }
  }

  /** The maps of the values on screen. */
  function askPlaces(columns: Source["columns"]): void {
    if (!placed?.length) {
      return;
    }
    const row = placed.map((column) => entries[column]?.field.value ?? null);
    const wanted = JSON.stringify(row);
    if (askedPlaces !== wanted) {
      askedPlaces = wanted;
      placed.forEach((column) => entries[column]?.map.element.classList.add("waiting"));
      const asked = columns.filter((_, column) => placed?.includes(column));
      options.ask({ type: "places", id: ++placesRequest, columns: asked, row });
    }
  }

  function askJson(source: Source, top: number, bottom: number): void {
    const area = { top, bottom, left: 0, right: source.columns.length - 1 };
    const copied = copyRequest(source, area, undefined, MAX_JSON);
    if (copied.type === "copyRefused") {
      asked = "";
      request++;
      json.textContent =
        copied.reason === "size"
          ? "Too long to show here. Copy As… can copy it as JSON."
          : "Some values are left to the server. Save the new row to see them.";
      return;
    }
    let { columns, rows } = copied;
    if (source.absent !== undefined) {
      const all = Array.from({ length: bottom - top + 1 }, (_, i) => source.get(top + i));
      const isThere = (_: unknown, column: number): boolean =>
        all.some((row) => row[column] !== undefined);
      if (all.some((row) => row.some((value, i) => value === undefined && isThere(value, i)))) {
        about.textContent = "Here, null also stands for the fields that a document does not have.";
      }
      columns = columns.filter(isThere);
      rows = rows.map((row) => row.filter(isThere));
    }
    const wanted = JSON.stringify([columns, rows]);
    if (asked !== wanted) {
      asked = wanted;
      options.ask({ type: "json", id: ++request, columns, rows });
    }
  }

  function move(by: number): void {
    const at = viewer.selected();
    if (at && ids.length === 1) {
      const focused = entries.findIndex(({ input }) => input === document.activeElement);
      keep(focused);
      viewer.select(at.row + by, focused < 0 ? at.column : focused);
    }
  }

  function open(): void {
    viewer.hideValue();
    if (!viewer.selected()) {
      viewer.select(0, 0);
    }
    panel.hidden = false;
    button.ariaPressed = "true";
    render();
  }

  function close(): void {
    // Hidden, a field would lose what was typed.
    entries.forEach((_, column) => {
      keep(column);
    });
    forget();
    panel.hidden = true;
    button.ariaPressed = "false";
    grid()?.focus();
  }

  function show(next: typeof look): void {
    look = next;
    render();
  }

  button.ariaPressed = "false";
  button.addEventListener("click", () => {
    if (panel.hidden) {
      open();
    } else {
      close();
    }
  });
  part(".close").addEventListener("click", close);
  previous.addEventListener("click", () => {
    move(-1);
  });
  next.addEventListener("click", () => {
    move(1);
  });
  asForm.addEventListener("click", () => {
    show("form");
  });
  asJson.addEventListener("click", () => {
    show("json");
  });
  panel.addEventListener("keydown", (event) => {
    if (event.altKey && (event.key === "ArrowUp" || event.key === "ArrowDown")) {
      event.preventDefault();
      move(event.key === "ArrowUp" ? -1 : 1);
    } else if (event.key === "Escape") {
      grid()?.focus();
    }
  });
  // Before the grid, which edits on Enter and goes back to one cell on Escape.
  host.addEventListener(
    "keydown",
    (event) => {
      if (event.target !== grid()) {
        return;
      }
      if (event.key === "Enter" && event.shiftKey) {
        event.preventDefault();
        event.stopPropagation();
        open();
        const column = viewer.selected()?.column ?? 0;
        (look === "form" ? entries[column]?.input : json)?.focus();
      } else if (event.key === "Escape" && !panel.hidden && !viewer.hideValue()) {
        event.stopPropagation();
        close();
      }
    },
    true,
  );

  let drawing = false;
  return {
    draw() {
      if (!viewer.area()) {
        // Other rows took the place of these: nothing typed may reach them.
        render();
      } else if (!drawing) {
        drawing = true;
        requestAnimationFrame(() => {
          drawing = false;
          render();
        });
      }
    },
    showJson({ id, text }) {
      if (id === request) {
        json.textContent = ids.length === 1 ? onlyObject(text) : text;
      }
    },
    showPlaces({ id, places }) {
      if (id !== placesRequest) {
        return;
      }
      if (!placed) {
        placed = places.map(({ column }) => column);
        render();
        return;
      }
      placed.forEach((column, i) => {
        const map = entries[column]?.map;
        map?.element.classList.remove("waiting");
        map?.show(places.find((place) => place.column === i));
      });
    },
  };
}
