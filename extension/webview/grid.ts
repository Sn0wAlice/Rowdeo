import type { FromResults, ToResults } from "../src/messages.ts";
import { Rows, visibleRows } from "./rows.ts";

declare function acquireVsCodeApi(): { postMessage(message: FromResults): void };
const vscode = acquireVsCodeApi();

const ROW_HEIGHT = 22;
/** Of the row numbers. */
const CORNER_WIDTH = 88;
/** Longer texts are cut in the cells; the side panel shows them whole. */
const CELL_CHARS = 300;

document.body.innerHTML = `
<header>
  <span class="mode" hidden></span>
  <select aria-label="Statement" hidden></select>
  <span class="status" role="status">Run a query to rope in some rows.</span>
  <span class="actions">
    <button class="more" hidden>Continue</button>
    <button class="stop secondary" hidden>Cancel</button>
  </span>
</header>
<div class="error text" role="alert" hidden></div>
<main>
  <div class="scroller" role="grid" aria-label="Results" aria-readonly="true" tabindex="0" hidden>
    <div class="head" role="row"></div>
    <div class="space"><div class="rows" role="presentation"></div></div>
  </div>
  <aside aria-label="Value" hidden>
    <div><strong></strong><button class="close secondary" aria-label="Close">✕</button></div>
    <div class="value text" tabindex="0"></div>
  </aside>
</main>`;

function find<T extends HTMLElement>(selector: string): T {
  const element = document.querySelector<T>(selector);
  if (!element) {
    throw new Error(`no ${selector}`);
  }
  return element;
}

const mode = find(".mode");
const picker = find<HTMLSelectElement>("select");
const status = find(".status");
const more = find(".more");
const stop = find(".stop");
const errorBox = find(".error");
const scroller = find(".scroller");
const head = find(".head");
const space = find(".space");
const body = find(".rows");
const aside = find("aside");

let statements: Rows[] = [];
let shown = 0;
let widths: number[] = [];
let selected: { row: number; column: number } | undefined;
let state: "idle" | "running" | "paused" | "done" | "failed" | "cancelled" = "idle";
let connection = "";
let maxRows = 0;
/** Rows loaded, all statements together, and how many before asking to continue. */
let loaded = 0;
let limit = 0;
let startedAt = 0;
let elapsed = 0;

const number = new Intl.NumberFormat("en-US");
const plural = (count: number, noun: string): string =>
  `${number.format(count)} ${noun}${count === 1 ? "" : "s"}`;

function showStatus(): void {
  const rows = statements[shown];
  const parts = [connection];
  const time = elapsed < 1000 ? `${elapsed.toFixed(0)} ms` : `${(elapsed / 1000).toFixed(1)} s`;
  if (state === "done" && rows?.count) {
    status.textContent = `${connection} · ${plural(rows.count, "row")} roped in ${time}`;
    return;
  }
  if (rows?.columns.length) {
    parts.push(plural(rows.count, "row"));
  } else if (rows && rows.affected !== null) {
    parts.push(`${plural(rows.affected, "row")} affected`);
  }
  parts.push(time);
  parts.push(
    {
      idle: "",
      running: "Running…",
      paused: "Paused: there may be more rows",
      done: "",
      failed: "Failed",
      cancelled: "Cancelled",
    }[state],
  );
  status.textContent = parts.filter((part) => part !== "").join(" · ");
}

function measure(): void {
  if (state === "running") {
    elapsed = performance.now() - startedAt;
  }
}

function setState(next: typeof state): void {
  measure();
  state = next;
  more.hidden = state !== "paused";
  stop.hidden = state !== "running" && state !== "paused";
  stop.textContent = state === "paused" ? "Stop" : "Cancel";
  showStatus();
}

/** Shows the columns of the current statement, sized after its first rows. */
function showStatement(): void {
  const rows = statements[shown];
  selected = undefined;
  aside.hidden = true;
  scroller.hidden = !rows?.columns.length;
  head.replaceChildren();
  if (!rows?.columns.length) {
    return;
  }
  const sample = Array.from({ length: Math.min(rows.count, 50) }, (_, i) => rows.get(i));
  widths = rows.columns.map(({ name, typeName }, column) => {
    const lengths = sample.map((row) => row[column]?.length ?? 4);
    const chars = Math.max(name.length + typeName.length + 2, ...lengths);
    return Math.min(Math.max(chars * 7.5 + 20, 60), 360);
  });
  head.append(cell("th corner", "#"));
  rows.columns.forEach(({ name, typeName }, column) => {
    const header = cell("th", name);
    header.setAttribute("role", "columnheader");
    header.title = `${name} (${typeName})`;
    const type = document.createElement("small");
    type.textContent = typeName;
    const grip = document.createElement("i");
    grip.addEventListener("pointerdown", (event) => {
      resize(event, column);
    });
    header.append(type, grip);
    head.append(header);
  });
  scroller.setAttribute("aria-colcount", String(rows.columns.length));
  scroller.scrollTo(0, 0);
  showWidths();
}

function showWidths(): void {
  const columns = widths.map((width) => `${width.toFixed(0)}px`).join(" ");
  scroller.style.setProperty("--columns", `${String(CORNER_WIDTH)}px ${columns}`);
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

/** Database content only ever goes through `textContent`: it cannot become markup. */
function cell(className: string, text: string): HTMLElement {
  const element = document.createElement("div");
  element.className = className;
  element.textContent = text;
  return element;
}

// ponytail: draws every column of the visible rows; draw only the visible ones if results with
// hundreds of columns feel slow.
function drawRows(): void {
  const rows = statements[shown];
  if (!rows?.columns.length) {
    return;
  }
  const viewHeight = scroller.clientHeight - head.offsetHeight;
  const view = visibleRows(rows.count, ROW_HEIGHT, scroller.scrollTop, viewHeight);
  space.style.height = `${String(view.height)}px`;
  body.style.transform = `translateY(${String(view.top)}px)`;
  scroller.setAttribute("aria-rowcount", String(rows.count));
  const lines: HTMLElement[] = [];
  for (let index = view.first; index < view.last; index++) {
    const line = cell(index % 2 ? "row odd" : "row", "");
    line.setAttribute("role", "row");
    line.setAttribute("aria-rowindex", String(index + 1));
    line.append(cell("corner", number.format(index + 1)));
    rows.get(index).forEach((value, column) => {
      const element = cell(value === null ? "null" : "", value?.slice(0, CELL_CHARS) ?? "NULL");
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
  const rows = statements[shown];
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
  const right = left + (widths[column] ?? 0) + CORNER_WIDTH;
  if (left < scroller.scrollLeft) {
    scroller.scrollLeft = left;
  } else if (right > scroller.scrollLeft + scroller.clientWidth) {
    scroller.scrollLeft = right - scroller.clientWidth;
  }
  if (!aside.hidden) {
    showValue();
  }
  draw();
}

function selectedValue(): string | null | undefined {
  return selected && statements[shown]?.get(selected.row)[selected.column];
}

function showValue(): void {
  const value = selectedValue();
  if (!selected || value === undefined) {
    return;
  }
  find("aside strong").textContent = statements[shown]?.columns[selected.column]?.name ?? "";
  const text = find(".value");
  text.textContent = value ?? "NULL";
  text.classList.toggle("null", value === null);
  aside.hidden = false;
}

function next(): void {
  if (loaded >= limit) {
    setState("paused");
  } else {
    vscode.postMessage({ type: "fetch" });
  }
}

window.addEventListener("message", ({ data }: MessageEvent<ToResults>) => {
  switch (data.type) {
    case "start":
      statements = [];
      shown = loaded = 0;
      connection = data.connection;
      limit = maxRows = data.maxRows;
      startedAt = performance.now();
      elapsed = 0;
      state = "idle";
      mode.hidden = data.readOnly;
      mode.textContent = "READ-WRITE";
      picker.hidden = true;
      picker.replaceChildren();
      errorBox.hidden = true;
      showStatement();
      setState("running");
      break;
    case "opened":
      next();
      break;
    case "batch": {
      if (data.columns) {
        statements[data.statement] = new Rows(data.columns);
        picker.add(new Option(`Statement ${String(data.statement + 1)}`));
        picker.hidden = statements.length < 2;
      }
      const rows = statements[data.statement];
      if (rows) {
        rows.add(data.rows, data.count);
        rows.affected = data.affected;
      }
      loaded += data.count;
      if (data.columns) {
        picker.selectedIndex = shown = data.statement;
        showStatement();
      }
      draw();
      if (data.done) {
        setState("done");
      } else {
        next();
      }
      break;
    }
    case "error":
      errorBox.textContent = data.message;
      errorBox.hidden = false;
      setState("failed");
      break;
    case "cancelled":
      setState("cancelled");
  }
});

more.addEventListener("click", () => {
  limit = loaded + maxRows;
  startedAt = performance.now() - elapsed;
  setState("running");
  next();
});
stop.addEventListener("click", () => {
  vscode.postMessage({ type: "cancel" });
});
picker.addEventListener("change", () => {
  shown = picker.selectedIndex;
  showStatement();
  showStatus();
  draw();
});
find(".close").addEventListener("click", () => {
  aside.hidden = true;
  scroller.focus();
});
scroller.addEventListener("scroll", draw);
new ResizeObserver(draw).observe(scroller);
setInterval(() => {
  if (state === "running") {
    measure();
    showStatus();
  }
}, 100);

body.addEventListener("mousedown", ({ target }) => {
  const { row, column } = (target as HTMLElement).dataset;
  if (row !== undefined && column !== undefined) {
    select(Number(row), Number(column));
  }
});
body.addEventListener("dblclick", showValue);
scroller.addEventListener("keydown", (event) => {
  const { row, column } = selected ?? { row: 0, column: 0 };
  const page = Math.floor(scroller.clientHeight / ROW_HEIGHT) - 2;
  const last = (statements[shown]?.count ?? 1) - 1;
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
  } else if (event.key === "Enter") {
    showValue();
  } else if (event.key === "Escape") {
    aside.hidden = true;
  }
});
document.addEventListener("copy", (event) => {
  const value = selectedValue();
  // Text selected by hand, in the side panel for instance, is copied as usual.
  if (value !== undefined && getSelection()?.isCollapsed !== false) {
    event.clipboardData?.setData("text/plain", value ?? "");
    event.preventDefault();
  }
});
vscode.postMessage({ type: "ready" });
