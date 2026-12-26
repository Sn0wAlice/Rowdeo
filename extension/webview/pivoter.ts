import { describe, isKey, ROWS, type Setup } from "./chart.ts";
import {
  fieldOf,
  firstPivot,
  headOf,
  HOWS,
  howsOf,
  labelOf,
  nameOf,
  place,
  tableOf,
  toChart,
  type By,
  type Field,
  type Head,
  type How,
  type Pivot,
  type Table,
  type Zone,
} from "./pivot.ts";
import { take, type Grid, type Taken } from "./taken.ts";
import { icon } from "./ui.ts";
import { number, plural } from "./viewer.ts";

// ponytail: shows them all in a page that scrolls; more would need the windowing of the grid.
const MAX_LINES = 500;
const MAX_CELLS = 60;

const ZONES: Record<Zone, string> = { rows: "Rows", columns: "Columns", values: "Values" };
const ORDER = Object.keys(ZONES) as Zone[];
const BYS: Record<By, string> = {
  value: "As is",
  day: "By day",
  month: "By month",
  year: "By year",
};

function element<K extends keyof HTMLElementTagNameMap>(
  tag: K,
  className = "",
  text = "",
): HTMLElementTagNameMap[K] {
  const made = document.createElement(tag);
  made.className = className;
  // Database content only ever goes through `textContent`: it cannot become markup.
  made.textContent = text;
  return made;
}

/** A dialog that groups and crosses the rows of a grid. `draw` opens its chart. */
export function createPivot(
  grid: Grid,
  button: HTMLButtonElement,
  draw: (taken: Taken, first: Setup) => void,
): void {
  const dialog = document.createElement("dialog");
  dialog.className = "pivoter";
  dialog.setAttribute("aria-labelledby", "pivot-title");
  dialog.innerHTML = `
  <header>
    <h2 id="pivot-title">Pivot table</h2>
    <button class="draw quiet" title="Draw this table">${icon("graph")} Chart</button>
    <button class="close quiet square" aria-label="Close" title="Close (Escape)">${icon("close")}</button>
  </header>
  <div class="builder">
  <ul class="fields" aria-label="Columns to add"></ul>
  <div class="zones">
    ${ORDER.map((zone) => `<div class="zone" data-zone="${zone}"><span id="zone-${zone}">${ZONES[zone]}</span><ul aria-labelledby="zone-${zone}"></ul></div>`).join("")}
  </div>
  <div class="setup">
    <p class="hint" id="pivot-keys">Drag the columns, or select one: arrow keys move it, Delete removes it.</p>
    <label>Order <span class="select"><select class="order"><option value="name">By name</option><option value="largest">Largest first</option></select>${icon("chevron")}</span></label>
  </div>
  </div>
  <p class="drawn"></p>
  <div class="crossed" tabindex="0" role="region" aria-label="Pivot table"></div>
  <div class="said" role="status"></div>`;
  document.body.append(dialog);
  const part = <T extends HTMLElement>(selector: string): T => {
    const found = dialog.querySelector<T>(selector);
    if (!found) {
      throw new Error(`no ${selector}`);
    }
    return found;
  };
  const fields = part(".fields");
  const order = part<HTMLSelectElement>(".order");
  const facts = part(".drawn");
  const crossed = part(".crossed");
  const said = part(".said");
  const chart = part<HTMLButtonElement>(".draw");

  let taken: Taken = { columns: [], rows: [], covered: "" };
  let pivot: Pivot = firstPivot([]);
  let table: Table | undefined;
  /** The columns `pivot` was made for. */
  let made = "";
  let dragged: { field: Field; from?: Zone } | undefined;

  const zoneOf = (field: Field): Zone | undefined =>
    ORDER.find((zone) => pivot[zone].includes(field));

  function showFields(): void {
    fields.replaceChildren(
      ...[...taken.columns.keys(), ROWS].map((column) => {
        const item = element("li");
        const add = element("button", "chip quiet");
        const name = nameOf(taken.columns, fieldOf(taken.columns, column));
        add.type = "button";
        add.draggable = true;
        add.dataset["column"] = String(column);
        add.append(element("span", "", name));
        add.ariaLabel = `Add ${name}`;
        add.title = name;
        item.append(add);
        return item;
      }),
    );
  }

  /** A list with the choices of a field. */
  function choices(
    field: Field,
    key: "how" | "by",
    offered: string[],
    names: Record<string, string>,
  ): HTMLElement {
    const box = element("span", "select");
    const list = element("select");
    list.append(...offered.map((value) => new Option(names[value], value)));
    list.value = field[key];
    list.dataset["key"] = key;
    list.ariaLabel = `${key === "how" ? "What to show of" : "How to group"} ${nameOf(taken.columns, field)}`;
    box.append(list);
    box.insertAdjacentHTML("beforeend", icon("chevron"));
    return box;
  }

  function showZones(): void {
    for (const zone of ORDER) {
      const items = pivot[zone].map((field, index) => {
        const item = element("li", "chip");
        const name = nameOf(taken.columns, field);
        const kind = taken.columns[field.column]?.kind;
        item.draggable = true;
        item.dataset["index"] = String(index);
        const handle = element("button", "handle quiet");
        handle.type = "button";
        handle.append(element("span", "", name));
        handle.title = name;
        handle.setAttribute("aria-describedby", "pivot-keys");
        item.append(handle);
        if (zone === "values" && kind) {
          item.append(choices(field, "how", howsOf(kind), HOWS));
        } else if (zone !== "values" && kind === "time") {
          item.append(choices(field, "by", Object.keys(BYS), BYS));
        }
        const remove = element("button", "remove quiet square");
        remove.type = "button";
        remove.ariaLabel = `Remove ${name}`;
        remove.title = "Remove (Delete)";
        remove.innerHTML = icon("close");
        item.append(remove);
        return item;
      });
      part(`[data-zone=${zone}] ul`).replaceChildren(...items);
    }
  }

  function showTable(): void {
    table = undefined;
    chart.disabled = pivot.values.length === 0;
    facts.replaceChildren(element("b", "", taken.covered));
    if (pivot.values.length === 0) {
      crossed.replaceChildren(element("p", "none", "Add a column to Values to fill the table."));
      return;
    }
    table = tableOf(taken.columns, taken.rows, pivot);
    const { rows, columns, names, cell, skipped } = table;
    const lines = rows.slice(0, MAX_LINES);
    const heads = columns.slice(0, Math.max(Math.floor(MAX_CELLS / names.length), 1));
    const notes = [
      ...(lines.length < rows.length
        ? [`The first ${number.format(lines.length)} of ${number.format(rows.length)} lines`]
        : []),
      ...(heads.length < columns.length
        ? [`The first ${number.format(heads.length)} of ${number.format(columns.length)} columns`]
        : []),
      ...(lines.length < rows.length || heads.length < columns.length
        ? ["Totals count everything"]
        : []),
      ...(skipped > 0 ? [`${plural(skipped, "value")} left out: not a number`] : []),
    ];
    facts.append(notes.map((note) => ` · ${note}`).join(""));

    const grouped = pivot.rows.length > 0;
    // Without columns to cross, the only one is the total already.
    const across: (Head | undefined)[] = pivot.columns.length > 0 ? [...heads, undefined] : heads;
    const title = (text: string, scope: string, className = ""): HTMLTableCellElement => {
      const head = element("th", className, text);
      head.scope = scope;
      return head;
    };
    const top = element("tr");
    const under = element("tr");
    const two = pivot.columns.length > 0 && names.length > 1;
    for (const field of pivot.rows) {
      const head = title(nameOf(taken.columns, field), "col");
      head.rowSpan = two ? 2 : 1;
      top.append(head);
    }
    if (!grouped) {
      const corner = element("td");
      corner.rowSpan = two ? 2 : 1;
      top.append(corner);
    }
    if (pivot.columns.length > 0) {
      for (const column of across) {
        const head = title(column ? headOf(column) : "Total", two ? "colgroup" : "col", "number");
        head.colSpan = names.length;
        head.classList.toggle("total", !column);
        top.append(head);
        if (two) {
          under.append(...names.map((name) => title(name, "col", "number")));
        }
      }
    } else {
      top.append(...names.map((name) => title(name, "col", "number")));
    }
    const line = (row: Head | undefined): HTMLTableRowElement => {
      const made = element("tr", row ? "" : "total");
      if (row && grouped) {
        made.append(...row.keys.map((key) => title(labelOf(key), "row", key ? "" : "nothing")));
      } else {
        const head = title("Total", "row");
        head.colSpan = Math.max(pivot.rows.length, 1);
        made.append(head);
      }
      for (const column of across) {
        for (const value of names.keys()) {
          const text = cell(row, column, value);
          made.append(element("td", column || !pivot.columns.length ? "" : "total", text ?? ""));
        }
      }
      return made;
    };
    const drawn = element("table");
    const [head, body, foot] = [element("thead"), element("tbody"), element("tfoot")];
    head.append(top, ...(two ? [under] : []));
    if (grouped) {
      body.append(...lines.map(line));
    }
    foot.append(line(undefined));
    drawn.append(head, body, foot);
    crossed.replaceChildren(drawn);
    crossed.ariaLabel = `Pivot table: ${names.join(", ")}`;
  }

  /** Shows `next`, and leaves the keyboard on the field that changed. */
  function change(next: Pivot, field?: Field, focused = ".handle"): void {
    pivot = next;
    showZones();
    showTable();
    const zone = field && zoneOf(field);
    if (field && zone) {
      const index = pivot[zone].indexOf(field);
      part(`[data-zone=${zone}] [data-index="${String(index)}"] ${focused}`).focus();
      const name = nameOf(taken.columns, field);
      const all = pivot[zone].length;
      said.textContent = `${name}: ${ZONES[zone]}, ${String(index + 1)} of ${String(all)}`;
    }
  }

  function remove(field: Field, zone: Zone): void {
    const index = pivot[zone].indexOf(field);
    change(place(pivot, field, undefined));
    said.textContent = `${nameOf(taken.columns, field)} removed`;
    // The next one takes the place, or the list to choose from.
    const next = part(`[data-zone=${zone}] ul`).children[Math.min(index, pivot[zone].length - 1)];
    (next?.querySelector<HTMLElement>(".handle") ?? part(".fields button")).focus();
  }

  /** The field that `target` belongs to. */
  function fieldAt(target: EventTarget | null): { field: Field; zone: Zone } | undefined {
    const item = (target as HTMLElement).closest<HTMLElement>("[data-index]");
    const zone = item?.closest<HTMLElement>("[data-zone]")?.dataset["zone"] as Zone | undefined;
    const field = zone && pivot[zone][Number(item?.dataset["index"])];
    return field && { field, zone };
  }

  button.addEventListener("click", () => {
    const now = take(grid);
    if (!now) {
      return;
    }
    taken = now;
    // The same columns keep the table that was made for them.
    const key = JSON.stringify(taken.columns.map(({ name, kind }) => [name, kind]));
    if (key !== made) {
      made = key;
      pivot = firstPivot(taken.columns);
    }
    order.value = pivot.largest ? "largest" : "name";
    said.textContent = "";
    showFields();
    change(pivot);
    dialog.showModal();
    part(".fields button").focus();
  });
  chart.addEventListener("click", () => {
    if (table) {
      const { names, rows, setup } = toChart(taken.columns, pivot, table);
      const covered = `Pivot table · ${taken.covered}`;
      draw({ columns: describe(names, rows), rows, covered, grouped: true }, setup);
    }
  });
  dialog.addEventListener("click", (event) => {
    const target = event.target as HTMLElement;
    const at = fieldAt(target);
    const added = target.closest<HTMLElement>("[data-column]")?.dataset["column"];
    if (target === dialog || target.closest(".close")) {
      dialog.close();
    } else if (at && target.closest(".remove")) {
      remove(at.field, at.zone);
    } else if (added !== undefined) {
      const field = fieldOf(taken.columns, Number(added));
      const column = taken.columns[field.column];
      const measured = !column || (column.kind === "number" && !isKey(column));
      const free = pivot.rows.length > 0 && pivot.columns.length === 0 ? "columns" : "rows";
      change(place(pivot, field, measured ? "values" : free), field);
    }
  });
  dialog.addEventListener("change", (event) => {
    const list = event.target as HTMLSelectElement;
    const at = fieldAt(list);
    if (list === order) {
      change({ ...pivot, largest: list.value === "largest" });
    } else if (at) {
      const field: Field =
        list.dataset["key"] === "how"
          ? { ...at.field, how: list.value as How }
          : { ...at.field, by: list.value as By };
      const others = pivot[at.zone].map((other) => (other === at.field ? field : other));
      change({ ...pivot, [at.zone]: others }, field, "select");
    }
  });
  dialog.addEventListener("keydown", (event) => {
    // Or it would undo a change that is out of sight.
    if (event.key.toLowerCase() === "z") {
      event.stopPropagation();
    }
    const at = fieldAt(event.target);
    if (!at || !(event.target as HTMLElement).closest(".handle")) {
      return;
    }
    const { field, zone } = at;
    if (event.key === "Delete" || event.key === "Backspace") {
      event.preventDefault();
      remove(field, zone);
      return;
    }
    const step = { ArrowLeft: -1, ArrowUp: -1, ArrowRight: 1, ArrowDown: 1 }[event.key];
    if (step === undefined) {
      return;
    }
    event.preventDefault();
    if (event.key === "ArrowLeft" || event.key === "ArrowRight") {
      const index = pivot[zone].indexOf(field) + step;
      if (index >= 0 && index < pivot[zone].length) {
        // `place` counts before the field leaves.
        change(place(pivot, field, zone, step > 0 ? index + 1 : index, zone), field);
      }
    } else {
      const to = ORDER[ORDER.indexOf(zone) + step];
      const next = to && place(pivot, field, to);
      if (next && next !== pivot) {
        change(next, field);
      }
    }
  });

  /** Before which field a drop goes. */
  function indexAt(zone: HTMLElement, { clientX, clientY }: DragEvent): number {
    const items = [...zone.querySelectorAll("[data-index]")];
    const found = items.findIndex((item) => {
      const { left, width, top, bottom } = item.getBoundingClientRect();
      return clientY < top || (clientY <= bottom && clientX < left + width / 2);
    });
    return found < 0 ? items.length : found;
  }
  const clear = (): void => {
    dialog.querySelectorAll(".over, .before").forEach((marked) => {
      marked.classList.remove("over", "before");
    });
  };
  const target = (event: DragEvent): HTMLElement | null =>
    dragged ? (event.target as HTMLElement).closest<HTMLElement>(".zone, .fields") : null;
  dialog.addEventListener("dragstart", (event) => {
    const at = fieldAt(event.target);
    const added = (event.target as HTMLElement).closest<HTMLElement>("[data-column]");
    dragged = at
      ? { field: at.field, from: at.zone }
      : added
        ? { field: fieldOf(taken.columns, Number(added.dataset["column"])) }
        : undefined;
    // Its name stays here: another page has no use for it.
    event.dataTransfer?.setData("application/x-rowdeo-field", "");
  });
  dialog.addEventListener("dragover", (event) => {
    clear();
    const over = target(event);
    const zone = over?.dataset["zone"];
    // Rows are counted, they do not group. What is not in a zone cannot leave it.
    if (!over || (zone ? dragged?.field.column === ROWS && zone !== "values" : !dragged?.from)) {
      return;
    }
    event.preventDefault();
    over.classList.add("over");
    if (zone) {
      over.querySelectorAll("[data-index]")[indexAt(over, event)]?.classList.add("before");
    }
  });
  dialog.addEventListener("drop", (event) => {
    const over = target(event);
    if (!over || !dragged) {
      return;
    }
    event.preventDefault();
    const { field, from } = dragged;
    const zone = over.dataset["zone"] as Zone | undefined;
    const at = indexAt(over, event);
    // No `dragend` comes from a field that the change takes out of the page.
    dragged = undefined;
    clear();
    if (zone) {
      change(place(pivot, field, zone, at, from), field);
    } else if (from) {
      remove(field, from);
    }
  });
  dialog.addEventListener("dragend", () => {
    dragged = undefined;
    clear();
  });
  dialog.addEventListener("close", () => {
    // A million values are not kept for nothing.
    taken = { columns: [], rows: [], covered: "" };
    table = undefined;
    crossed.replaceChildren();
  });
}
