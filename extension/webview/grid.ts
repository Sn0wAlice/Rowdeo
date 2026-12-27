import type { FromResults, ToResults } from "../src/messages.ts";
import { createEmpty, type Empty } from "./empty.ts";
import { copyRequest } from "./copy.ts";
import { createFormatter } from "./formatter.ts";
import { createPanel, ROW_KEYS } from "./panel.ts";
import { createPivot } from "./pivoter.ts";
import { createPlot } from "./plot.ts";
import { Rows } from "./rows.ts";
import { createToolbar } from "./toolbar.ts";
import { find, icon, keys, onFocus, showFacts, showMessage } from "./ui.ts";
import { createViewer, duration, plural } from "./viewer.ts";

declare function acquireVsCodeApi(): { postMessage(message: FromResults): void };
const vscode = acquireVsCodeApi();

document.body.innerHTML = `
<header>
  <span class="mode" hidden>${icon("unlock")} Read-write</span>
  <span class="select" hidden><select aria-label="Statement"></select>${icon("chevron")}</span>
  <span class="status" role="status"></span>
  <span class="actions">
    <button class="row-panel quiet" title="Show the selected row on the side (${ROW_KEYS})">${icon("panel")} Row</button>
    <button class="open-chart quiet" title="Draw the selected cells, or every loaded row">${icon("graph")} Chart</button>
    <button class="open-pivot quiet" title="Group and cross the selected cells, or every loaded row">${icon("table")} Pivot</button>
    <button class="format quiet" title="Choose how the selected column is shown. Its values do not change">${icon("ruler")} Format…</button>
    <button class="copy-as quiet" title="Copy the selected cells in another format (${keys("⇧⌘C", "Ctrl+Shift+C")})">${icon("copy")} Copy As…</button>
    <button class="export quiet" title="Write these rows to a file">${icon("export")} Export…</button>
    <button class="more" hidden>Continue</button>
    <button class="stop secondary" hidden>Cancel</button>
  </span>
</header>
<div class="message" role="alert" hidden></div>
<main></main>`;

const mode = find(".mode");
const picker = find<HTMLSelectElement>("select");
const pickerBox = find(".select");
const status = find(".status");
const more = find(".more");
const stop = find(".stop");
const errorBox = find(".message");
const copy = find<HTMLButtonElement>(".copy-as");
const exportButton = find<HTMLButtonElement>(".export");
const viewer = createViewer(find("main"), {
  onSelect: () => {
    showStatus();
    panel.draw();
  },
  onOpen: (url) => {
    vscode.postMessage({ type: "openLink", url });
  },
  onRefuse: (reason) => {
    vscode.postMessage({ type: "copyRefused", reason });
  },
});
const rowButton = find<HTMLButtonElement>(".row-panel");
const panel = createPanel(find("main"), {
  source: () => statements[shown],
  viewer,
  button: rowButton,
  ask: (request) => {
    vscode.postMessage(request);
  },
});
const formatButton = find<HTMLButtonElement>(".format");
const formatter = createFormatter({
  source: () => statements[shown],
  viewer,
  button: formatButton,
  // The same query again keeps its formats.
  keyOf: (columns, column) => JSON.stringify([columns, column]),
  ask: (request) => {
    vscode.postMessage(request);
  },
});
const toolbar = createToolbar({
  source: () => statements[shown],
  viewer,
  ask: (request) => {
    vscode.postMessage(request);
  },
});
const chartButton = find<HTMLButtonElement>(".open-chart");
const pivotButton = find<HTMLButtonElement>(".open-pivot");
const drawn = {
  source: () => statements[shown],
  viewer,
  // A later statement has started, or all are over.
  scope: () => ({ complete: state === "done" || shown < statements.length - 1, which: "" }),
};
createPivot(drawn, pivotButton, createPlot(drawn, chartButton));
const showEmpty = createEmpty(find("main"));

const RUN_KEYS = keys("⌘⌥Enter", "Ctrl+Alt+Enter");

let statements: Rows[] = [];
let shown = 0;
let state: "idle" | "running" | "paused" | "done" | "failed" | "cancelled" = "idle";
let connection = "";
let maxRows = 0;
/** Rows loaded, all statements together, and how many before asking to continue. */
let loaded = 0;
let limit = 0;
/** What an export still has to send: another query may replace the rows meanwhile. */
let exporting: string[] | undefined;
let startedAt = 0;
let elapsed = 0;

/** What stands in for the rows of the statement on screen, when it has none. */
function empty(): Empty | undefined {
  const rows = statements[shown];
  if (rows?.count) {
    return undefined;
  }
  // A later statement has started, or all are over.
  if (rows && (state === "done" || shown < statements.length - 1)) {
    if (rows.columns.length > 0) {
      return { scene: "tumbleweed", title: "No rows", text: "The query ran, and found nothing." };
    }
    // PostgreSQL also counts 0 rows for a SET or a CREATE.
    return rows.affected
      ? { scene: "caught", title: `${plural(rows.affected, "row")} affected` }
      : { scene: "caught", title: "Done", text: "The statement ran, and has no rows to show." };
  }
  switch (state) {
    case "idle":
      return {
        scene: "logo",
        title: "Run a query to rope in some rows",
        text: `Open a SQL file and press ${RUN_KEYS}. With a selection, only the selection runs.`,
        actions: [
          {
            label: "New Query",
            run: () => {
              vscode.postMessage({ type: "newQuery" });
            },
          },
        ],
      };
    case "running":
      return { scene: "twirl", title: "Rounding up your rows…" };
    case "failed":
      return {
        scene: "broken",
        title: "The query failed",
        text: "The error is above. Fix the query and run it again.",
      };
    case "cancelled":
      return {
        scene: "coil",
        title: "Query cancelled",
        text: "It was stopped before its first row.",
      };
    default:
      return undefined;
  }
}

function showStatus(): void {
  find("header").hidden = state === "idle";
  showEmpty(empty());
  const rows = statements[shown];
  const time = duration(elapsed);
  copy.hidden = rowButton.hidden = chartButton.hidden = pivotButton.hidden = !rows?.count;
  formatButton.hidden = !rows?.count;
  formatter.draw();
  toolbar.draw();
  copy.disabled = !viewer.area();
  exportButton.hidden = !rows?.count;
  exportButton.disabled = exporting !== undefined;
  const selection = viewer.describe();
  document.body.classList.toggle("working", state === "running");
  if (state === "done" && rows?.count) {
    const roped = `${plural(rows.count, "row")} roped in ${time}`;
    showFacts(status, ...facts(roped, connection, selection));
    return;
  }
  const parts: string[] = [];
  if (rows?.columns.length) {
    parts.push(plural(rows.count, "row"));
  } else if (rows && rows.affected !== null) {
    parts.push(`${plural(rows.affected, "row")} affected`);
  }
  const now = {
    idle: "",
    running: "Running…",
    paused: "Paused: there may be more rows",
    done: "",
    failed: "Failed",
    cancelled: "Cancelled",
  }[state];
  showFacts(status, ...facts(now, ...parts, time, connection, selection));
}

/** Without those that have nothing to say. */
function facts(...all: string[]): [string, ...string[]] {
  const [first = "", ...others] = all.filter((fact) => fact !== "");
  return [first, ...others];
}

function copyAs(): void {
  const rows = statements[shown];
  vscode.postMessage(copyRequest(rows ?? new Rows([]), viewer.area()));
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
      pickerBox.hidden = true;
      picker.replaceChildren();
      showMessage(errorBox, "error", "");
      viewer.show(statements[shown]);
      setState("running");
      break;
    case "copyAs":
      copyAs();
      break;
    case "askColumn":
      toolbar.goToColumn();
      break;
    case "goToColumn":
    case "buttons":
      toolbar.answer(data);
      break;
    case "exportNext":
      vscode.postMessage({ type: "exportRows", rows: exporting?.shift() ?? null });
      break;
    case "exportEnd":
      exporting = undefined;
      showStatus();
      break;
    case "formatted":
      formatter.answer(data);
      break;
    case "json":
      panel.showJson(data);
      break;
    case "places":
      panel.showPlaces(data);
      break;
    case "opened":
      next();
      break;
    case "batch": {
      if (data.columns) {
        statements[data.statement] = new Rows(data.columns);
        picker.add(new Option(`Statement ${String(data.statement + 1)}`));
        pickerBox.hidden = statements.length < 2;
      }
      const rows = statements[data.statement];
      if (rows) {
        rows.add(data.rows, data.count);
        rows.affected = data.affected;
      }
      loaded += data.count;
      if (data.columns) {
        picker.selectedIndex = shown = data.statement;
        viewer.show(statements[shown]);
        formatter.show();
      }
      viewer.draw();
      panel.draw();
      if (data.done) {
        setState("done");
      } else {
        next();
      }
      break;
    }
    case "error":
      showMessage(errorBox, "error", data.message);
      setState("failed");
      break;
    case "cancelled":
      setState("cancelled");
  }
});

copy.addEventListener("click", copyAs);
exportButton.addEventListener("click", () => {
  const rows = statements[shown];
  if (rows) {
    exporting = rows.json();
    showStatus();
    vscode.postMessage({ type: "export", columns: rows.columns, count: rows.count });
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
  viewer.show(statements[shown]);
  formatter.show();
  showStatus();
});
setInterval(() => {
  if (state === "running") {
    measure();
    showStatus();
  }
}, 100);

showStatus();
onFocus((focused) => {
  vscode.postMessage({ type: "focus", focused });
});
vscode.postMessage({ type: "ready" });
