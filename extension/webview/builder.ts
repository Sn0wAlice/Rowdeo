import type { DraftValue, FromBuilder, Summary, ToBuilder } from "../src/messages.ts";
import {
  answerText,
  draftOf,
  groupsText,
  isShown,
  isWhole,
  linked,
  namesOf,
  sortable,
  spotText,
  summariesOf,
  SUMMARIES,
  toggled,
  unjoined,
  valueText,
  withColumns,
  withoutTable,
  type Spot,
  type State,
} from "./building.ts";
import { createFilterDialog } from "./filter.ts";
import { find, icon, keys, showMessage } from "./ui.ts";

declare function acquireVsCodeApi(): { postMessage(message: FromBuilder): void };
const vscode = acquireVsCodeApi();

const LIMIT = 100;
/** The SQL waits this long for the next letter of a number. */
const PAUSE_MS = 80;
/** A click may move a little. */
const DRAG_PX = 5;

document.body.innerHTML = `
<main>
  <header>
    <h1>Query Builder</h1>
    <p class="about muted"></p>
  </header>
  <section aria-label="Tables">
    <div class="canvas">
      <div class="cards"></div>
      <svg class="links" aria-hidden="true"></svg>
    </div>
    <button type="button" class="add secondary">${icon("add")} Add Table…</button>
  </section>
  <section class="joins" hidden>
    <h2>Joins</h2>
    <p class="hint muted">To join two tables, drag a column onto one of the other, or choose both here.</p>
    <ol></ol>
  </section>
  <section class="columns">
    <h2>Columns</h2>
    <p class="hint muted"></p>
    <ol></ol>
    <button type="button" class="rows secondary">${icon("add")} Number of Rows</button>
  </section>
  <section class="conditions">
    <h2>Conditions</h2>
    <p class="hint muted">All the rows. The funnel of a column chooses some of them.</p>
    <ol></ol>
  </section>
  <section class="sorts">
    <h2>Sort</h2>
    <ol></ol>
    <button type="button" class="sort secondary">${icon("add")} Add Sort</button>
  </section>
  <section>
    <h2><label for="limit">Rows at most</label></h2>
    <input id="limit" type="number" min="1" max="4294967295" step="1" value="${String(LIMIT)}" placeholder="No limit">
  </section>
</main>
<aside aria-label="SQL">
  <pre tabindex="0" aria-label="SQL of the query"></pre>
  <div class="notes"></div>
  <div class="buttons">
    <button type="button" class="run" title="Run (${keys("⌘⏎", "Ctrl+Enter")})">Run</button>
    <button type="button" class="edit secondary">Open in Editor</button>
  </div>
  <div class="result" role="status" hidden></div>
</aside>`;

const cards = find(".cards");
const canvas = find(".canvas");
const links = find<HTMLElement>(".links") as unknown as SVGSVGElement;
const limit = find<HTMLInputElement>("#limit");
const result = find(".result");
const runButton = find<HTMLButtonElement>(".run");
const editButton = find<HTMLButtonElement>(".edit");
const addButton = find<HTMLButtonElement>(".add");

let state: State = { tables: [], columns: [], conditions: [], sorts: [], limit: LIMIT };
let names: string[] = [];
/** Number of the last draft that was sent. */
let sent = 0;
let timer: ReturnType<typeof setTimeout> | undefined;
/** From where to where the mouse drags a column, in the window. */
let dragged: [Point, Point] | undefined;
/** The column of the open dialog. */
let filtering: Spot = { table: 0, column: "" };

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

/** `key` finds it again once the page is drawn anew, so that the keyboard stays there. */
function iconButton(
  name: Parameters<typeof icon>[0],
  label: string,
  key: string,
  click: () => void,
): HTMLButtonElement {
  const button = element("button", "", "quiet square");
  button.type = "button";
  button.title = button.ariaLabel = label;
  button.dataset.key = key;
  button.innerHTML = icon(name);
  button.addEventListener("click", click);
  return button;
}

interface Choice {
  value: string;
  text: string;
}

function list(
  choices: Choice[],
  value: string,
  label: string,
  key: string,
  choose: (value: string) => void,
): HTMLElement {
  const box = element("span", "", "select");
  const select = element("select");
  select.ariaLabel = label;
  select.dataset.key = key;
  select.append(...choices.map((choice) => new Option(choice.text, choice.value)));
  select.value = value;
  select.addEventListener("change", () => {
    choose(select.value);
  });
  box.append(select);
  box.insertAdjacentHTML("beforeend", icon("chevron"));
  return box;
}

const without = <T>(items: readonly T[], at: number): T[] => items.filter((_, i) => i !== at);
const replaced = <T>(items: readonly T[], at: number, item: T): T[] =>
  items.map((old, i) => (i === at ? item : old));

const dialog = createFilterDialog({
  ask: ({ id, column, test }) => {
    const path = state.tables[filtering.table]?.path ?? [];
    vscode.postMessage({ type: "filter", id, path, column, test });
  },
  onFilter: (column, condition) => {
    const { table } = filtering;
    const at = state.conditions.findIndex((own) => own.table === table && own.column === column);
    const next = condition && { table, column, answer: condition.answer };
    const { conditions } = state;
    change({
      ...state,
      conditions: !next
        ? without(conditions, at)
        : at < 0
          ? [...conditions, next]
          : replaced(conditions, at, next),
    });
  },
});

function openFilter(spot: Spot): void {
  const table = state.tables[spot.table];
  const column = table?.columns.find(({ name }) => name === spot.column);
  if (table && column?.filter) {
    filtering = spot;
    dialog.open(column.filter, table.days, column.typeName, conditionOf(spot)?.answer);
  }
}

const conditionOf = ({ table, column }: Spot): State["conditions"][number] | undefined =>
  state.conditions.find((own) => own.table === table && own.column === column);

/** Only when the tables change: the lists keep their place. */
function drawCards(): void {
  const drawn = state.tables.map(({ path, columns }, table) => {
    const name = names[table] ?? "";
    const card = element("article");
    const head = element("header");
    const title = element("h3", name);
    title.title = path.join(".");
    head.append(title, element("span", path.slice(0, -1).join("."), "muted"));
    if (state.tables.length > 1) {
      head.append(
        iconButton("close", `Remove ${name}`, `remove-${String(table)}`, () => {
          change(withoutTable(state, table), true);
        }),
      );
    }
    const rows = element("ul");
    rows.append(
      ...columns.map(({ name: column, typeName, filter }) => {
        const spot = { table, column };
        const key = `${String(table)}.${column}`;
        const row = element("li");
        row.dataset.table = String(table);
        row.dataset.column = column;
        const label = element("label", "", "check");
        const input = element("input");
        input.type = "checkbox";
        input.dataset.key = `show-${key}`;
        input.addEventListener("change", () => {
          change(toggled(state, spot));
        });
        label.append(input, element("span", column, "name"), element("small", typeName, "muted"));
        label.title = `${column} ${typeName}`;
        row.append(label);
        if (filter) {
          const label = `Choose rows by ${column}`;
          row.append(
            iconButton("filter", label, `filter-${key}`, () => {
              openFilter(spot);
            }),
          );
        }
        return row;
      }),
    );
    rows.addEventListener("scroll", drawLinks);
    card.append(head, rows);
    return card;
  });
  cards.replaceChildren(...drawn);
}

function rowOf({ table, column }: Spot): HTMLElement | undefined {
  const rows = cards.children[table]?.querySelectorAll<HTMLElement>("li") ?? [];
  return [...rows].find((row) => row.dataset.column === column);
}

/** What is chosen, on the cards. */
function markCards(): void {
  for (const row of cards.querySelectorAll<HTMLElement>("li")) {
    const spot = { table: Number(row.dataset.table), column: row.dataset.column ?? "" };
    const input = row.querySelector("input");
    if (input) {
      input.checked = isShown(state, spot);
    }
    const button = row.querySelector("button");
    if (button) {
      const own = conditionOf(spot);
      button.classList.toggle("on", own !== undefined);
      button.innerHTML = icon(own ? "filtered" : "filter");
      button.title = button.ariaLabel = own
        ? `${spot.column} ${answerText(own.answer)}: change`
        : `Choose rows by ${spot.column}`;
    }
  }
}

function drawJoins(): void {
  const items = state.tables.flatMap((table, at) => {
    const { join } = table;
    if (at === 0) {
      return [];
    }
    const name = names[at] ?? "";
    const { on, keepAll, guessed } = join ?? { on: [], keepAll: false, guessed: false };
    const set = (next: Partial<NonNullable<typeof join>>): void => {
      const own = { on, keepAll, guessed, ...next };
      change({ ...state, tables: replaced(state.tables, at, { ...table, join: own }) });
    };
    const none = { value: "", text: "Choose a column" };
    const theirs = state.tables.slice(0, at).flatMap(({ columns }, to) =>
      columns.map(({ name: there }) => ({
        value: JSON.stringify([to, there]),
        text: `${names[to] ?? ""}.${there}`,
      })),
    );
    const ours = table.columns.map(({ name: here }) => ({ value: here, text: `${name}.${here}` }));
    const pairs = on.length > 0 ? on : [{ here: "", to: 0, there: "" }];
    const lines = pairs.map((pair, index) => {
      const line = element("div", "", "pair");
      const key = `join-${String(at)}-${String(index)}`;
      const put = (next: Partial<typeof pair>): void => {
        set({ on: replaced(pairs, index, { ...pair, ...next }), guessed: false });
      };
      line.append(
        list(
          [none, ...theirs],
          pair.there === "" ? "" : JSON.stringify([pair.to, pair.there]),
          `Column that ${name} must match`,
          `${key}-there`,
          (value) => {
            const [to, there] = value === "" ? [0, ""] : (JSON.parse(value) as [number, string]);
            put({ to, there });
          },
        ),
        element("span", "="),
        list([none, ...ours], pair.here, `Column of ${name}`, `${key}-here`, (here) => {
          put({ here });
        }),
      );
      if (pairs.length > 1) {
        line.append(
          iconButton("close", "Remove these columns", `${key}-remove`, () => {
            set({ on: without(pairs, index), guessed: false });
          }),
        );
      } else {
        line.append(element("span", "", "square"));
      }
      return line;
    });
    const item = element("li");
    const more = element("button", "", "quiet");
    more.type = "button";
    more.innerHTML = `${icon("add")} Add Columns`;
    more.dataset.key = `join-${String(at)}-more`;
    more.addEventListener("click", () => {
      set({ on: [...pairs, { here: "", to: 0, there: "" }] });
    });
    // A new pair waits until this one is chosen.
    more.disabled = !pairs.every(isWhole);
    const keep = element("label", "", "check");
    const box = element("input");
    box.type = "checkbox";
    box.checked = keepAll;
    box.dataset.key = `join-${String(at)}-keep`;
    box.addEventListener("change", () => {
      set({ keepAll: box.checked });
    });
    keep.append(box, element("span", `Also rows that match nothing in ${name}`));
    const settings = element("div", "", "settings");
    settings.append(keep, more);
    item.append(...lines, settings);
    if (guessed) {
      const message = element("div");
      showMessage(message, "warning", "Not declared, guessed from the names: check it.");
      item.append(message);
    }
    return [item];
  });
  find(".joins").hidden = items.length === 0;
  find(".joins ol").replaceChildren(...items);
}

function drawColumns(): void {
  const { columns, tables } = state;
  const items = columns.map((value, at) => {
    const item = element("li");
    const key = `column-${String(at)}`;
    const text = value.type === "rows" ? valueText(value, names) : spotText(value, names);
    item.append(element("span", text, "name"));
    if (value.type === "column") {
      const own = tables[value.table]?.columns.find(({ name }) => name === value.column);
      const choices = summariesOf(own?.filter ?? null).map((summary) => ({
        value: summary,
        text: SUMMARIES[summary],
      }));
      item.append(
        list(
          [{ value: "", text: "As it is" }, ...choices],
          value.summary ?? "",
          `What to show of ${text}`,
          key,
          (chosen) => {
            const summary = chosen === "" ? null : (chosen as Summary);
            // It stays the one that sorts the rows.
            const next = { ...value, summary };
            const old = JSON.stringify(value);
            const alone = columns.filter((other) => JSON.stringify(other) === old).length === 1;
            const sorts = state.sorts.map((sort) =>
              alone && JSON.stringify(sort.value) === old ? { ...sort, value: next } : sort,
            );
            change(withColumns({ ...state, sorts }, replaced(columns, at, next)));
          },
        ),
      );
    }
    const up = iconButton("up", `Move ${text} up`, `${key}-up`, () => {
      const others = without(columns, at);
      change({ ...state, columns: [...others.slice(0, at - 1), value, ...others.slice(at - 1)] });
      find(`[data-key="column-${String(Math.max(at - 1, 0))}-up"]`).focus();
    });
    up.disabled = at === 0;
    item.append(
      up,
      iconButton("close", `Remove ${text}`, `${key}-remove`, () => {
        change(withColumns(state, without(columns, at)));
      }),
    );
    return item;
  });
  find(".columns ol").replaceChildren(...items);
  const hint = find(".columns .hint");
  hint.textContent =
    columns.length === 0
      ? "All of them. Tick some in the tables to choose."
      : groupsText(state, names);
  hint.hidden = hint.textContent === "";
  find<HTMLButtonElement>(".rows").disabled = columns.some(({ type }) => type === "rows");
}

function drawConditions(): void {
  const items = state.conditions.map((condition, at) => {
    const item = element("li");
    const name = spotText(condition, names);
    const text = element("span", name, "name");
    text.append(element("span", ` ${answerText(condition.answer)}`, "muted"));
    const key = `condition-${String(at)}`;
    item.append(
      text,
      iconButton("filtered", `Change the condition on ${name}`, key, () => {
        openFilter(condition);
      }),
      iconButton("close", `Remove the condition on ${name}`, `${key}-remove`, () => {
        change({ ...state, conditions: without(state.conditions, at) });
      }),
    );
    return item;
  });
  find(".conditions ol").replaceChildren(...items);
  find(".conditions .hint").hidden = items.length > 0;
}

/** Those that sort nothing yet. */
const unsorted = (): DraftValue[] =>
  sortable(state).filter(
    (value) => !state.sorts.some((sort) => JSON.stringify(sort.value) === JSON.stringify(value)),
  );

function drawSorts(): void {
  const free = unsorted();
  const items = state.sorts.map((sort, at) => {
    const item = element("li");
    const key = `sort-${String(at)}`;
    const values = [sort.value, ...free].map((value) => ({
      value: JSON.stringify(value),
      text: valueText(value, names),
    }));
    const put = (next: Partial<typeof sort>): void => {
      change({ ...state, sorts: replaced(state.sorts, at, { ...sort, ...next }) });
    };
    const orders = [
      { value: "", text: "Ascending" },
      { value: "descending", text: "Descending" },
    ];
    item.append(
      list(values, JSON.stringify(sort.value), "Sort by", key, (value) => {
        put({ value: JSON.parse(value) as DraftValue });
      }),
      list(orders, sort.descending ? "descending" : "", "Order", `${key}-order`, (order) => {
        put({ descending: order !== "" });
      }),
      iconButton("close", "Remove this sort", `${key}-remove`, () => {
        change({ ...state, sorts: without(state.sorts, at) });
      }),
    );
    return item;
  });
  find(".sorts ol").replaceChildren(...items);
  find<HTMLButtonElement>(".sort").disabled = free.length === 0;
}

const SVG = "http://www.w3.org/2000/svg";

interface Point {
  x: number;
  y: number;
}

function curve(from: Point, to: Point, className: string): SVGPathElement {
  const bend = Math.max(24, Math.abs(to.x - from.x) / 2);
  const path = document.createElementNS(SVG, "path");
  // Of two cards one above the other, both ends are on the right.
  const [a, b] = to.x > from.x + 1 ? [bend, -bend] : to.x < from.x - 1 ? [-bend, bend] : [24, 24];
  path.setAttribute(
    "d",
    `M${String(from.x)} ${String(from.y)} C${String(from.x + a)} ${String(from.y)} ${String(to.x + b)} ${String(to.y)} ${String(to.x)} ${String(to.y)}`,
  );
  path.setAttribute("class", className);
  return path;
}

/** A line from column to column. A column that is scrolled away has its line end on the edge. */
function drawLinks(): void {
  const origin = canvas.getBoundingClientRect();
  const box = (spot: Spot): { left: number; right: number; y: number } | undefined => {
    const row = rowOf(spot);
    const around = row?.parentElement?.getBoundingClientRect();
    if (!row || !around) {
      return undefined;
    }
    const { top, height } = row.getBoundingClientRect();
    const y = Math.min(Math.max(top + height / 2, around.top), around.bottom);
    return {
      left: around.left - origin.left,
      right: around.right - origin.left,
      y: y - origin.top,
    };
  };
  const paths = state.tables.flatMap(({ join }, table) =>
    (join?.on ?? []).filter(isWhole).flatMap(({ here, to, there }) => {
      const [from, end] = [box({ table: to, column: there }), box({ table, column: here })];
      if (!from || !end) {
        return [];
      }
      const [x, endX] =
        end.left > from.right
          ? [from.right, end.left]
          : end.right < from.left
            ? [from.left, end.right]
            : [Math.max(from.right, end.right), Math.max(from.right, end.right)];
      const className = join?.guessed ? "guessed" : "";
      return [curve({ x, y: from.y }, { x: endX, y: end.y }, className)];
    }),
  );
  if (dragged) {
    const [from, to] = dragged.map(({ x, y }) => ({ x: x - origin.left, y: y - origin.top }));
    paths.push(...(from && to ? [curve(from, to, "guessed")] : []));
  }
  links.replaceChildren(...paths);
}

/** Asks for the statement of what is on the page. */
function compose(): void {
  clearTimeout(timer);
  const id = ++sent;
  const missing = unjoined(state);
  if (missing > 0) {
    const name = names[missing] ?? "";
    refuse("warning", `Choose the columns that join ${name}.`);
    return;
  }
  timer = setTimeout(() => {
    vscode.postMessage({ type: "compose", id, draft: draftOf(state) });
  }, PAUSE_MS);
}

function refuse(kind: "warning" | "error", message: string): void {
  find("pre").textContent = "";
  find(".notes").replaceChildren();
  runButton.disabled = editButton.disabled = true;
  showMessage(result, kind, message);
}

function change(next: State, tables = false): void {
  const active = document.activeElement as HTMLElement | null;
  const key = active?.dataset.key;
  const section = active?.closest("section");
  state = next;
  names = namesOf(state.tables);
  if (tables) {
    drawCards();
  }
  markCards();
  drawJoins();
  drawColumns();
  drawConditions();
  drawSorts();
  drawLinks();
  if (key !== undefined && document.activeElement === document.body) {
    // What was removed gives way to the one that took its place, or to the one before.
    const again = document.querySelector<HTMLElement>(`[data-key="${CSS.escape(key)}"]`);
    const before = key.replace(/\d+/, (n) => String(Math.max(Number(n) - 1, 0)));
    const other = document.querySelector<HTMLElement>(`[data-key="${CSS.escape(before)}"]`);
    const more = section?.querySelector<HTMLElement>(":scope > button:enabled");
    (again ?? other ?? more ?? addButton).focus();
  }
  compose();
}

addButton.addEventListener("click", () => {
  addButton.disabled = true;
  vscode.postMessage({ type: "add", paths: state.tables.map(({ path }) => path) });
});
find(".rows").addEventListener("click", () => {
  change(withColumns(state, [...state.columns, { type: "rows" }]));
  find(`[data-key="column-${String(state.columns.length - 1)}-remove"]`).focus();
});
find(".sort").addEventListener("click", () => {
  const [value] = unsorted();
  if (value) {
    change({ ...state, sorts: [...state.sorts, { value, descending: false }] });
    find(`[data-key="sort-${String(state.sorts.length - 1)}"]`).focus();
  }
});
limit.addEventListener("input", () => {
  if (limit.validity.valid) {
    state = { ...state, limit: limit.value === "" ? null : limit.valueAsNumber };
    compose();
  } else {
    sent++;
    clearTimeout(timer);
    refuse("warning", "The number of rows must be a whole number, from 1. Empty means no limit.");
  }
});
runButton.addEventListener("click", () => {
  showMessage(result, "ok", "");
  vscode.postMessage({ type: "run", draft: draftOf(state) });
});
editButton.addEventListener("click", () => {
  showMessage(result, "ok", "");
  vscode.postMessage({ type: "edit", draft: draftOf(state) });
});
document.addEventListener("keydown", (event) => {
  if (
    event.key === "Enter" &&
    (event.metaKey || event.ctrlKey) &&
    !document.querySelector("dialog[open]")
  ) {
    event.preventDefault();
    runButton.click();
  }
});

/** The column under the mouse, in another table than the one it comes from. */
function targetOf(event: PointerEvent, from: Spot): HTMLElement | undefined {
  const row = document.elementFromPoint(event.clientX, event.clientY)?.closest<HTMLElement>("li");
  const isOther = row?.dataset.table !== undefined && Number(row.dataset.table) !== from.table;
  return isOther ? row : undefined;
}

cards.addEventListener("pointerdown", (down) => {
  const row = (down.target as Element).closest<HTMLElement>("li");
  if (down.button !== 0 || !row || (down.target as Element).closest("button")) {
    return;
  }
  const from = { table: Number(row.dataset.table), column: row.dataset.column ?? "" };
  const drag = new AbortController();
  const { signal } = drag;
  let over: HTMLElement | undefined;
  let moved = false;
  const end = (): void => {
    drag.abort();
    over?.classList.remove("over");
    canvas.classList.remove("dragging");
    dragged = undefined;
    drawLinks();
  };
  const move = (event: PointerEvent): void => {
    // Released where the page could not see it.
    if (event.buttons === 0) {
      end();
      return;
    }
    moved ||= Math.hypot(event.clientX - down.clientX, event.clientY - down.clientY) > DRAG_PX;
    if (!moved) {
      return;
    }
    canvas.classList.add("dragging");
    over?.classList.remove("over");
    over = targetOf(event, from);
    over?.classList.add("over");
    dragged = [
      { x: down.clientX, y: down.clientY },
      { x: event.clientX, y: event.clientY },
    ];
    drawLinks();
  };
  const drop = (event: PointerEvent): void => {
    const target = moved ? targetOf(event, from) : undefined;
    end();
    if (target) {
      const to = { table: Number(target.dataset.table), column: target.dataset.column ?? "" };
      change(linked(state, from, to));
    }
  };
  window.addEventListener("pointermove", move, { signal });
  window.addEventListener("pointerup", drop, { signal });
  window.addEventListener("pointercancel", end, { signal });
  window.addEventListener(
    "keydown",
    (event) => {
      if (event.key === "Escape") {
        end();
      }
    },
    { signal },
  );
});
new ResizeObserver(drawLinks).observe(canvas);

window.addEventListener("message", ({ data }: MessageEvent<ToBuilder>) => {
  switch (data.type) {
    case "open": {
      const about = find(".about");
      about.textContent = data.connection;
      if (!data.readOnly) {
        about.insertAdjacentHTML(
          "beforeend",
          ` <span class="writes">${icon("unlock")} read-write</span>`,
        );
      }
      break;
    }
    case "table":
      addButton.disabled = false;
      change({ ...state, tables: [...state.tables, { ...data.table, join: data.join }] }, true);
      addButton.focus();
      break;
    case "kept":
      addButton.disabled = false;
      addButton.focus();
      break;
    case "composed":
      if (data.id === sent) {
        find("pre").textContent = data.sql;
        find(".notes").replaceChildren(
          ...data.notes.map((note) => {
            const box = element("div");
            showMessage(box, "warning", note);
            return box;
          }),
        );
        runButton.disabled = editButton.disabled = false;
        showMessage(result, "ok", "");
      }
      break;
    case "refused":
      if (data.id === sent) {
        refuse("error", data.message);
      }
      break;
    case "filter":
      dialog.answer(data.id, data.filter, data.error);
      break;
    case "failed":
      if (addButton.disabled) {
        addButton.disabled = false;
        addButton.focus();
      }
      showMessage(result, "error", data.message);
      break;
  }
});

runButton.disabled = editButton.disabled = addButton.disabled = true;
vscode.postMessage({ type: "ready" });
