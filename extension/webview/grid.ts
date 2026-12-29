import type { FromResults, Statement, ToResults } from "../src/messages.ts";
import { createEmpty, type Empty } from "./empty.ts";
import { copyRequest } from "./copy.ts";
import { createFormatter } from "./formatter.ts";
import { createPanel, ROW_KEYS } from "./panel.ts";
import { createPivot } from "./pivoter.ts";
import { createPlot } from "./plot.ts";
import { Rows } from "./rows.ts";
import { createScript } from "./script.ts";
import { effect, progress, type RunState } from "./steps.ts";
import { createToolbar } from "./toolbar.ts";
import { find, icon, keys, onFocus, showFacts, showMessage } from "./ui.ts";
import { createViewer, duration, plural } from "./viewer.ts";

declare function acquireVsCodeApi(): { postMessage(message: FromResults): void };
const vscode = acquireVsCodeApi();

document.body.innerHTML = `
<header>
  <span class="mode" hidden>${icon("unlock")} Read-write</span>
  <span class="select" hidden><select aria-label="Statement"></select>${icon("chevron")}</span>
  <i class="colour"></i>
  <span class="status" role="status"></span>
  <span class="actions">
    <button class="row-panel quiet" title="Show the selected row on the side (${ROW_KEYS})">${icon("panel")} Row</button>
    <button class="open-chart quiet" title="Draw the selected cells, or every loaded row">${icon("graph")} Chart</button>
    <button class="open-pivot quiet" title="Group and cross the selected cells, or every loaded row">${icon("table")} Pivot</button>
    <button class="format quiet" title="Choose how the selected column is shown. Its values do not change">${icon("ruler")} Format…</button>
    <button class="copy-as quiet" title="Copy the selected cells in another format (${keys("⇧⌘C", "Ctrl+Shift+C")})">${icon("copy")} Copy As…</button>
    <button class="export quiet" title="Write these rows to a file">${icon("export")} Export…</button>
    <button class="compare quiet" title="Run this query again and compare its rows with another query or a table">${icon("compare")} Compare…</button>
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
const compareButton = find<HTMLButtonElement>(".compare");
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

const script = createScript(find("main"), {
  open: (index) => {
    choose(index);
    picker.value = String(index);
  },
  goTo,
});

const RUN_KEYS = keys("⌘⌥Enter", "Ctrl+Alt+Enter");

/** The list of the statements, in place of the rows of one. */
const SCRIPT = -1;

let statements: Rows[] = [];
/** The same, as they were written. Empty until the user has answered every question. */
let outline: Statement[] = [];
/** How long each one took, for those that are over. */
let times: number[] = [];
let endedAt = 0;
let shown = 0;
let state: RunState = "idle";
let connection = "";
let maxRows = 0;
let compares = false;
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
  if (rows?.count || shown === SCRIPT) {
    return undefined;
  }
  // A later statement has started, or all are over.
  if (rows && (state === "done" || shown < statements.length - 1)) {
    if (rows.columns.length > 0) {
      return { scene: "tumbleweed", title: "No rows", text: "The query ran, and found nothing." };
    }
    const title = effect(outline[shown], rows);
    return title === "Done"
      ? { scene: "caught", title, text: "The statement ran, and has no rows to show." }
      : { scene: "caught", title };
  }
  switch (state) {
    case "idle":
      return {
        scene: "logo",
        title: "Run a query to rope in some rows",
        text: `Open a query file and press ${RUN_KEYS}. With a selection, only the selection runs.`,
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
      return outline.length > 0
        ? { scene: "twirl", title: "Rounding up your rows…" }
        : { scene: "twirl", title: "Getting ready…" };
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
  // In a script, a statement that is over has its own time, whatever became of the others.
  const own = outline.length > 1 ? times[shown] : undefined;
  const over = state === "done" || own !== undefined;
  // Before that, it is the user who takes their time.
  const time = outline.length > 0 ? duration(own ?? elapsed) : "";
  copy.hidden = rowButton.hidden = chartButton.hidden = pivotButton.hidden = !rows?.count;
  formatButton.hidden = !rows?.count;
  formatter.draw();
  toolbar.draw();
  copy.disabled = !viewer.area();
  exportButton.hidden = !rows?.count;
  compareButton.hidden = !rows?.count || !compares;
  exportButton.disabled = exporting !== undefined;
  const selection = viewer.describe();
  document.body.classList.toggle("working", state === "running");
  if (over && rows?.count) {
    const roped = `${plural(rows.count, "row")} roped in ${time}`;
    showFacts(status, ...facts(roped, connection, selection));
    return;
  }
  if (shown === SCRIPT) {
    showFacts(
      status,
      ...facts(...progress(outline, statements, times.length, state), time, connection),
    );
    return;
  }
  const parts: string[] = [];
  if (rows?.columns.length) {
    parts.push(plural(rows.count, "row"));
  } else if (rows) {
    parts.push(effect(outline[shown], rows));
  }
  const now = {
    idle: "",
    running: outline.length > 0 ? "Running…" : "Getting ready…",
    paused: "Paused: there may be more rows",
    done: "",
    failed: "Failed",
    cancelled: "Cancelled",
  }[state];
  showFacts(status, ...facts(over ? "" : now, ...parts, time, connection, selection));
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
  showScript();
}

function showScript(): void {
  const list = { statements: outline, given: statements, times, state };
  script.show(shown === SCRIPT ? list : undefined);
}

function choose(index: number): void {
  shown = index;
  viewer.show(statements[shown]);
  formatter.show();
  showStatus();
  showScript();
}

function goTo(line: number): void {
  vscode.postMessage({ type: "goTo", line });
}

/** The error, and a way to the mistake: where the server saw it, or where the statement starts. */
function showError(message: string, line: number | null): void {
  showMessage(errorBox, "error", message);
  const at = line ?? outline[times.length]?.line;
  if (at !== undefined) {
    const go = document.createElement("button");
    go.className = "quiet";
    go.textContent = `Go to Line ${String(at)}`;
    go.addEventListener("click", () => {
      goTo(at);
    });
    errorBox.append(go);
  }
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
      outline = [];
      times = [];
      endedAt = 0;
      shown = loaded = 0;
      connection = data.connection;
      find(".colour").dataset["colour"] = data.colour ?? "";
      limit = maxRows = data.maxRows;
      ({ compares } = data);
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
    case "script":
      // The questions are over: from here, it is the server that takes its time.
      startedAt = performance.now();
      outline = data.statements;
      if (outline.length > 1) {
        shown = SCRIPT;
        picker.add(new Option("Script", String(SCRIPT)));
      }
      setState("running");
      break;
    case "opened":
      next();
      break;
    case "batch": {
      if (data.columns) {
        statements[data.statement] = new Rows(data.columns);
        if (outline.length > 1 && data.columns.length > 0) {
          const name = `Statement ${String(data.statement + 1)}`;
          picker.add(new Option(name, String(data.statement)));
          pickerBox.hidden = false;
        }
      }
      const rows = statements[data.statement];
      if (rows) {
        rows.add(data.rows, data.count, data.missing);
        rows.affected = data.affected;
      }
      loaded += data.count;
      if (data.columns && outline.length < 2) {
        viewer.show(rows);
        formatter.show();
      }
      if (data.statementDone) {
        measure();
        times.push(elapsed - endedAt);
        endedAt = elapsed;
      }
      script.draw();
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
      showError(data.message, data.line);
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
compareButton.addEventListener("click", () => {
  vscode.postMessage({ type: "compare" });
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
  choose(Number(picker.value));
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
