import type { FromResults, ToResults } from "../src/messages.ts";
import { createEmpty, type Empty } from "./empty.ts";
import { Rows } from "./rows.ts";
import { createViewer, duration, find, plural } from "./viewer.ts";

declare function acquireVsCodeApi(): { postMessage(message: FromResults): void };
const vscode = acquireVsCodeApi();

document.body.innerHTML = `
<header>
  <span class="mode" hidden></span>
  <select aria-label="Statement" hidden></select>
  <span class="status" role="status"></span>
  <span class="actions">
    <button class="more" hidden>Continue</button>
    <button class="stop secondary" hidden>Cancel</button>
  </span>
</header>
<div class="error text" role="alert" hidden></div>
<main></main>`;

const mode = find(".mode");
const picker = find<HTMLSelectElement>("select");
const status = find(".status");
const more = find(".more");
const stop = find(".stop");
const errorBox = find(".error");
const viewer = createViewer(find("main"));
const showEmpty = createEmpty(find("main"));

const RUN_KEYS = navigator.platform.startsWith("Mac") ? "⌘⌥Enter" : "Ctrl+Alt+Enter";

let statements: Rows[] = [];
let shown = 0;
let state: "idle" | "running" | "paused" | "done" | "failed" | "cancelled" = "idle";
let connection = "";
let maxRows = 0;
/** Rows loaded, all statements together, and how many before asking to continue. */
let loaded = 0;
let limit = 0;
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
  showEmpty(empty());
  const rows = statements[shown];
  const parts = [connection];
  const time = duration(elapsed);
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
      viewer.show(statements[shown]);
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
        viewer.show(statements[shown]);
      }
      viewer.draw();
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
  viewer.show(statements[shown]);
  showStatus();
});
setInterval(() => {
  if (state === "running") {
    measure();
    showStatus();
  }
}, 100);

showEmpty(empty());
vscode.postMessage({ type: "ready" });
