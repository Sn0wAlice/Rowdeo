import type { Editing, FromTable, TableRequest, ToTable } from "../src/messages.ts";
import { Edits, type Value } from "./edits.ts";
import { createEmpty, type Empty } from "./empty.ts";
import { Rows } from "./rows.ts";
import { find, icon, showFacts, showMessage } from "./ui.ts";
import { createViewer, duration, number, plural, type Source } from "./viewer.ts";

declare function acquireVsCodeApi(): { postMessage(message: FromTable): void };
const vscode = acquireVsCodeApi();

const UNDO_KEY = navigator.platform.startsWith("Mac") ? "⌘Z" : "Ctrl+Z";
const REDO_KEY = navigator.platform.startsWith("Mac") ? "⇧⌘Z" : "Ctrl+Shift+Z";
/** A button that is only an icon: its name shows on hover, with its keys. */
const tool = (name: string, look: Parameters<typeof icon>[0], label: string, keys = ""): string =>
  `<button type="button" class="${name} quiet square" aria-label="${label}" title="${label}${keys && ` (${keys})`}">${icon(look)}</button>`;

document.body.innerHTML = `
<header>
  ${tool("refresh", "refresh", "Refresh")}
  <form class="field">
    <label>WHERE <input class="filter" spellcheck="false" placeholder="amount > 100 AND name LIKE 'A%'"></label>
    <button class="apply quiet">Apply</button>
  </form>
  <label class="field">${icon("search")}<input class="search" type="search" aria-label="Search loaded rows" placeholder="Search loaded rows"></label>
</header>
<div class="tools" role="toolbar" aria-label="Edit rows" hidden>
  <span class="mode">${icon("unlock")} Read-write</span>
  <span class="group">
    <button class="add quiet">${icon("add")} Add Row</button>
    ${tool("copy", "copy", "Duplicate Row")}
    ${tool("delete", "trash", "Delete Row")}
  </span>
  <span class="group">
    <button class="set-null quiet" title="Set the selected cell to NULL">Set NULL</button>
    <button class="set-default quiet" title="Leave the selected cell to the server">Set DEFAULT</button>
  </span>
  <span class="group">
    ${tool("undo", "undo", "Undo", UNDO_KEY)}
    ${tool("redo", "redo", "Redo", REDO_KEY)}
  </span>
  <span class="note"></span>
  <span class="pending" hidden>
    <button class="discard secondary">Discard</button>
    <button class="review"></button>
  </span>
</div>
<div class="message" role="alert" hidden></div>
<main></main>
<footer>
  <span class="status" role="status"></span>
  <button class="more quiet" hidden>Load More</button>
  <button class="stop quiet" hidden>Cancel</button>
</footer>
<dialog aria-labelledby="review-title" tabindex="-1">
  <h2 id="review-title"></h2>
  <div class="sql" tabindex="0"></div>
  <div class="buttons">
    <button class="back secondary">Back</button>
    <button class="save">Save Changes</button>
  </div>
</dialog>`;

const filter = find<HTMLInputElement>(".filter");
const search = find<HTMLInputElement>(".search");
const status = find(".status");
const more = find(".more");
const stop = find(".stop");
const errorBox = find(".message");
const button = (name: string): HTMLButtonElement => find<HTMLButtonElement>(`.${name}`);
const dialog = find<HTMLDialogElement>("dialog");
const viewer = createViewer(find("main"), {
  onSort: (column) => {
    if (hasUnsaved()) {
      return;
    }
    // Ascending, descending, then the order of the table again.
    if (sort?.column !== column) {
      sort = { column, descending: false };
    } else {
      sort = sort.descending ? null : { column, descending: true };
    }
    load(true);
  },
  onEnd: () => {
    // While searching, this would load the whole table to look for one more match.
    if (search.value === "" && hasMore && !loading) {
      load(false);
    }
  },
  onSelect: () => {
    showTools();
  },
  canEdit: (row) => canEdit(idOf(row)),
  onEdit: (row, column, value) => {
    edits.set(idOf(row), column, value);
    edited();
  },
});

const showEmpty = createEmpty(find("main"));

let rows = new Rows([]);
let sort: TableRequest["sort"] = null;
/** The filter of the rows on screen: a half-typed one waits for Apply. */
let applied = "";
let id = 0;
let loading = false;
let fresh = false;
let hasMore = false;
/** How the last load ended. */
let outcome: "done" | "failed" | "cancelled" = "done";
let startedAt = 0;
let elapsed = 0;
let matches: number[] | undefined;
let editing: Editing = { insert: false, key: [], automatic: [] };
const edits = new Edits((index) => rows.get(index));
/** Waiting for the review or for the end of the save. */
let busy = false;

function load(fromStart: boolean, message = ""): void {
  fresh = fromStart;
  loading = true;
  hasMore = false;
  startedAt = performance.now();
  showError(message);
  const offset = fromStart ? 0 : rows.count;
  vscode.postMessage({ type: "load", id: ++id, filter: applied, sort, offset });
  showStatus();
}

function finish(how: typeof outcome): void {
  outcome = how;
  loading = false;
  elapsed = performance.now() - startedAt;
  showStatus();
}

/** What stands in for the rows, when there is none to show. */
function empty(): Empty | undefined {
  if (source.count > 0) {
    return undefined;
  }
  const again = {
    label: "Try Again",
    run: () => {
      load(true);
    },
  };
  if (loading) {
    return { scene: "twirl", title: "Rounding up your rows…" };
  }
  if (rows.count > 0) {
    const clear = {
      label: "Clear Search",
      run: () => {
        search.value = "";
        search.dispatchEvent(new Event("input"));
        search.focus();
      },
    };
    const title = "No loaded row matches your search";
    return hasMore
      ? {
          scene: "miss",
          title,
          text: `Only the ${number.format(rows.count)} loaded rows were searched. To search the whole table, use WHERE.`,
          actions: [clear, { label: "Load More", run: loadMore }],
        }
      : { scene: "miss", title, actions: [clear] };
  }
  if (outcome === "failed") {
    return {
      scene: "broken",
      title: "The rows could not be read",
      text: "The error is above.",
      actions: [again],
    };
  }
  if (outcome === "cancelled") {
    return {
      scene: "coil",
      title: "Loading cancelled",
      text: "It was stopped before the first row.",
      actions: [again],
    };
  }
  if (applied.trim() !== "") {
    const clear = {
      label: "Clear Filter",
      run: () => {
        filter.value = "";
        find<HTMLFormElement>("form").requestSubmit();
        filter.focus();
      },
    };
    return { scene: "miss", title: "No row matches this filter", actions: [clear] };
  }
  return {
    scene: "tumbleweed",
    title: "Nothing but tumbleweed",
    text: "There are no rows here yet.",
    actions: editing.insert
      ? [
          {
            label: "Add Row",
            run: () => {
              button("add").click();
            },
          },
        ]
      : [],
  };
}

/** Says that the typed filter is not the one of the rows on screen. */
function showFilter(): void {
  button("apply").classList.toggle("waiting", filter.value !== applied);
}

function loadMore(): void {
  load(false);
}

function showStatus(): void {
  showEmpty(empty());
  const loaded = `${plural(rows.count, "row")}${hasMore || loading ? " loaded" : ""}`;
  const found =
    matches && `${number.format(matches.length)} of ${number.format(rows.count)} loaded rows match`;
  showFacts(status, found ?? loaded, loading ? "Loading…" : duration(elapsed));
  document.body.classList.toggle("working", loading);
  stop.hidden = !loading;
  more.hidden = !hasMore || loading;
}

function showError(message: string): void {
  showMessage(errorBox, "error", message);
}

/** New rows come first, then the loaded rows that contain the searched text. */
const source: Source = {
  get columns() {
    return rows.columns;
  },
  get count() {
    return edits.added + (matches?.length ?? rows.count);
  },
  get: (index) => edits.row(idOf(index)),
  label: (index) => (idOf(index) < 0 ? "new" : number.format(idOf(index) + 1)),
  rowMark: (index) => edits.mark(idOf(index)),
  cellMark: (index, column) => (edits.isUpdated(idOf(index), column) ? "updated" : undefined),
};

/** The row of `edits` on a line of the grid. */
function idOf(index: number): number {
  const loaded = index - edits.added;
  return loaded < 0 ? -1 - index : (matches?.[loaded] ?? loaded);
}

function searchRows(): void {
  const text = search.value.toLowerCase();
  matches = undefined;
  if (text === "") {
    return;
  }
  const found: number[] = [];
  for (let index = 0; index < rows.count; index++) {
    if (edits.row(index).some((value) => value?.toLowerCase().includes(text))) {
      found.push(index);
    }
  }
  matches = found;
}

function canEdit(id: number): boolean {
  // What is under review must stay as it is.
  return !busy && (id < 0 || (editing.key.length > 0 && edits.mark(id) !== "deleted"));
}

/** Reading the table again would lose the changes. */
function hasUnsaved(): boolean {
  if (edits.count > 0) {
    showMessage(errorBox, "warning", "Save or discard your changes first.");
  }
  return edits.count > 0;
}

function showTools(): void {
  const at = viewer.selected();
  const id = at && idOf(at.row);
  const editable = id !== undefined && canEdit(id);
  const { count } = edits;
  find(".tools").inert = busy;
  button("add").disabled = !editing.insert;
  button("copy").disabled = !editing.insert || id === undefined;
  button("delete").disabled = id === undefined || (id >= 0 && editing.key.length === 0);
  const deleted = id !== undefined && edits.mark(id) === "deleted";
  button("delete").title = button("delete").ariaLabel = deleted ? "Restore Row" : "Delete Row";
  button("delete").classList.toggle("on", deleted);
  button("set-null").disabled = !editable;
  button("set-default").disabled = id === undefined || id >= 0;
  button("undo").disabled = !edits.canUndo;
  button("redo").disabled = !edits.canRedo;
  const pending = find(".pending");
  if (count === 0 && pending.contains(document.activeElement)) {
    find(".scroller").focus();
  }
  pending.hidden = count === 0;
  button("review").textContent = `Review ${plural(count, "Change")}`;
}

function edited(): void {
  showError("");
  vscode.postMessage({ type: "pending", count: edits.count });
  showTools();
  showStatus();
  viewer.draw();
}

function addRow(row: Value[]): void {
  viewer.select(-1 - edits.add(row), 0);
  edited();
}

/** Runs on the selected cell. */
function onSelected(name: string, action: (id: number, column: number) => void): void {
  button(name).addEventListener("click", () => {
    const at = viewer.selected();
    if (at) {
      action(idOf(at.row), at.column);
      edited();
      find(".scroller").focus();
    }
  });
}

window.addEventListener("message", ({ data }: MessageEvent<ToTable>) => {
  switch (data.type) {
    case "review":
      find("#review-title").textContent = `Review ${plural(edits.count, "Change")}`;
      find(".sql").textContent = data.sql;
      button("save").disabled = false;
      button("back").disabled = false;
      dialog.showModal();
      // Not its SQL, which would get a focus ring before any key.
      dialog.focus();
      return;
    case "saved":
      edits.saved(data.error === null ? undefined : data.applied);
      settle();
      load(true, data.error ?? "");
      return;
    case "refused":
      settle();
      showError(data.message);
      return;
    case "editing":
      if (data.id === id) {
        ({ editing } = data);
        find(".tools").hidden = !editing.insert && editing.key.length === 0;
        find(".note").textContent =
          editing.key.length === 0 ? "No primary key: rows can only be added." : "";
        showTools();
        showStatus();
      }
      return;
  }
  if (data.id !== id) {
    return;
  }
  if (data.type === "error") {
    showError(data.message);
  }
  if (!loading) {
    return;
  }
  if (data.type === "rows") {
    if (fresh && data.columns) {
      fresh = false;
      const before = rows.columns;
      // A server may leave the columns out when there is no row.
      rows = new Rows(data.columns.length > 0 ? data.columns : before);
      rows.add(data.rows, data.count);
      searchRows();
      if (JSON.stringify(before) === JSON.stringify(rows.columns)) {
        viewer.replace(source);
      } else {
        viewer.show(source);
      }
      viewer.sorted(sort?.column, sort?.descending ?? false);
    } else {
      rows.add(data.rows, data.count);
      searchRows();
      viewer.draw();
    }
    showStatus();
    return;
  }
  if (data.type === "done") {
    hasMore = data.more;
  }
  finish(data.type === "error" ? "failed" : "done");
  viewer.draw();
});

find("form").addEventListener("submit", (event) => {
  event.preventDefault();
  if (!hasUnsaved()) {
    applied = filter.value;
    showFilter();
    load(true);
  }
});
find(".refresh").addEventListener("click", () => {
  if (!hasUnsaved()) {
    load(true);
  }
});
more.addEventListener("click", loadMore);
stop.addEventListener("click", () => {
  vscode.postMessage({ type: "cancel" });
  hasMore = false;
  finish("cancelled");
});
filter.addEventListener("input", showFilter);
search.addEventListener("input", () => {
  searchRows();
  viewer.replace(source);
  showStatus();
});

button("add").addEventListener("click", () => {
  addRow(rows.columns.map(() => undefined));
});
button("copy").addEventListener("click", () => {
  const at = viewer.selected();
  if (at) {
    const { automatic } = editing;
    const row = edits.row(idOf(at.row));
    addRow(rows.columns.map(({ name }, i) => (automatic.includes(name) ? undefined : row[i])));
  }
});
onSelected("delete", (row) => {
  edits.delete(row);
});
onSelected("set-null", (row, column) => {
  edits.set(row, column, null);
});
onSelected("set-default", (row, column) => {
  edits.set(row, column, undefined);
});
for (const [name, action] of [
  [
    "undo",
    () => {
      edits.undo();
    },
  ],
  [
    "redo",
    () => {
      edits.redo();
    },
  ],
  [
    "discard",
    () => {
      edits.discard();
    },
  ],
] as const) {
  button(name).addEventListener("click", () => {
    action();
    edited();
  });
}
document.addEventListener("keydown", (event) => {
  const typing = event.target instanceof HTMLInputElement;
  if ((event.metaKey || event.ctrlKey) && event.key.toLowerCase() === "z" && !typing && !busy) {
    event.preventDefault();
    // A disabled button does nothing.
    button(event.shiftKey ? "redo" : "undo").click();
  }
});

function settle(): void {
  busy = false;
  dialog.close();
  vscode.postMessage({ type: "pending", count: edits.count });
  showTools();
}
button("review").addEventListener("click", () => {
  busy = true;
  showError("");
  showTools();
  vscode.postMessage({ type: "review", changes: edits.changes(rows.columns) });
});
button("back").addEventListener("click", () => {
  dialog.close();
});
dialog.addEventListener("cancel", (event) => {
  // Escape does not stop a save.
  if (button("back").disabled) {
    event.preventDefault();
  }
});
dialog.addEventListener("close", () => {
  busy = false;
  showTools();
});
button("save").addEventListener("click", () => {
  button("save").disabled = true;
  button("back").disabled = true;
  vscode.postMessage({ type: "save" });
});
load(true);
