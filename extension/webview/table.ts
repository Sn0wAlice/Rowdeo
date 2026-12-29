import type {
  Editing,
  FilterColumn,
  FromTable,
  Relation,
  TableRequest,
  TableView,
  ToTable,
  Unsaved,
} from "../src/messages.ts";
import { hint, invitation, leading } from "../src/relations.ts";
import { copyRequest } from "./copy.ts";
import { Edits, type Value } from "./edits.ts";
import { createEmpty, type Empty } from "./empty.ts";
import { createDashboard } from "./explore.ts";
import { createFilterDialog } from "./filter.ts";
import { createFormatter } from "./formatter.ts";
import { createPanel, ROW_KEYS } from "./panel.ts";
import { createPivot } from "./pivoter.ts";
import { createPlot } from "./plot.ts";
import { withBreaks } from "./record.ts";
import { compared, type Shown } from "./reviewing.ts";
import { Rows } from "./rows.ts";
import type { Area } from "./selection.ts";
import { createToolbar } from "./toolbar.ts";
import { find, icon, keys, onFocus, showFacts, showMessage } from "./ui.ts";
import { createViewer, duration, number, plural, type Source } from "./viewer.ts";
import { Where, type Answer } from "./where.ts";

declare function acquireVsCodeApi(): { postMessage(message: FromTable): void };
const vscode = acquireVsCodeApi();

const UNDO_KEY = keys("⌘Z", "Ctrl+Z");
const REDO_KEY = keys("⇧⌘Z", "Ctrl+Shift+Z");
/** A button that is only an icon: its name shows on hover, with its keys. */
const tool = (
  name: string,
  look: Parameters<typeof icon>[0],
  label: string,
  shortcut = "",
): string =>
  `<button type="button" class="${name} quiet square" aria-label="${label}" title="${label}${shortcut && ` (${shortcut})`}">${icon(look)}</button>`;

document.body.innerHTML = `
<header>
  ${tool("refresh", "refresh", "Refresh")}
  <span class="views" role="group" aria-label="View" hidden>
    <button class="show-rows quiet" aria-pressed="true">Rows</button>
    <button class="show-explore quiet" aria-pressed="false">Explore</button>
  </span>
  <form class="field">
    <label><span class="language">WHERE</span> <input class="filter" spellcheck="false" placeholder="amount > 100 AND name LIKE 'A%'"></label>
    ${tool("saved-filters", "bookmark", "Saved Filters")}
    <button class="apply quiet">Apply</button>
  </form>
  ${tool("keep", "pin", "Keep Open: the next table will not take the place of this one")}
  <label class="field">${icon("search")}<input class="search" type="search" aria-label="Search loaded rows" placeholder="Search loaded rows"></label>
</header>
<div class="tools" role="toolbar" aria-label="Edit rows" hidden>
  <span class="place"><i class="colour"></i><span></span></span>
  <span class="mode"></span>
  <span class="group">
    <button class="add quiet">${icon("add")} Add Row</button>
    ${tool("copy", "copy", "Duplicate Row")}
    ${tool("delete", "trash", "Delete Row")}
  </span>
  <span class="group">
    <button class="set-null quiet" title="Set the selected cell to NULL (Delete)">Set NULL</button>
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
  <button class="count quiet" title="Ask the server how many rows match. It may take a while on a big table" hidden></button>
  <button class="row-panel quiet" title="Show the selected row on the side (${ROW_KEYS})">${icon("panel")} Row</button>
  <button class="open-chart quiet" title="Draw the selected cells, or every loaded row">${icon("graph")} Chart</button>
  <button class="open-pivot quiet" title="Group and cross the selected cells, or every loaded row">${icon("table")} Pivot</button>
  <button class="format quiet" title="Choose how the selected column is shown. Its values do not change">${icon("ruler")} Format…</button>
  <button class="copy-as quiet" title="Copy the selected cells in another format (${keys("⇧⌘C", "Ctrl+Shift+C")})">${icon("copy")} Copy As…</button>
  <button class="related quiet" title="See the rows of other tables that go with this one (F12)" hidden>${icon("references")} Related Rows…</button>
  <button class="export quiet" title="Write the whole table to a file, filtered and sorted as it is here">${icon("export")} Export…</button>
  <button class="more quiet" hidden>Load More</button>
  <button class="stop quiet" hidden>Cancel</button>
</footer>
<dialog aria-labelledby="review-title" tabindex="-1">
  <h2 id="review-title"></h2>
  <p class="where"><i class="colour"></i><span></span></p>
  <div class="compared" tabindex="0" role="region" aria-label="Values before and after"></div>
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
button("keep").hidden = true;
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
    showStatus();
  },
  onFollow: (row, column) => {
    follow(row, rows.columns[column]?.name ?? null);
  },
  onFilter: (column) => {
    const { name, typeName } = rows.columns[column] ?? { name: "", typeName: "" };
    filterColumn(name, typeName);
  },
  onOpen: (url) => {
    vscode.postMessage({ type: "openLink", url });
  },
  onRefuse: (reason) => {
    vscode.postMessage({ type: "copyRefused", reason });
  },
  canEdit: (row, column) => canEdit(idOf(row), column),
  onLocked: () => {
    if (!frozen() && !editable()) {
      showMessage(errorBox, "warning", whyLocked());
    }
  },
  onEdit: (row, column, value) => {
    edits.set([idOf(row)], column, value);
    edited();
  },
  onWrite: writeCells,
});
const panel = createPanel(find("main"), {
  source: () => source,
  viewer,
  button: button("row-panel"),
  ask: (request) => {
    vscode.postMessage(request);
  },
  edit: {
    idOf,
    canEdit,
    set(ids, column, value) {
      edits.set(ids, column, value);
      edited();
    },
  },
});

const formatter = createFormatter({
  source: () => source,
  viewer,
  button: button("format"),
  keyOf: (columns, column) => columns[column]?.name ?? "",
  ask: (request) => {
    vscode.postMessage(request);
  },
});

const toolbar = createToolbar({
  source: () => source,
  viewer,
  ask: (request) => {
    vscode.postMessage(request);
  },
});

const drawn = {
  source: () => source,
  viewer,
  scope: () => ({
    complete: !hasMore && !loading && ended.rows.outcome === "done",
    which:
      (applied.trim() && " that match the filter") +
      (matches ? `${applied.trim() && " and"} that match your search` : "") +
      (edits.count > 0 ? ", with your unsaved changes" : ""),
  }),
};
createPivot(drawn, button("open-pivot"), createPlot(drawn, button("open-chart")));

const dashboard = createDashboard(find("main"), {
  onFilter: filterBy,
  onClear: () => {
    filterBy("");
  },
  onColumn: ({ name, typeName }) => {
    filterColumn(name, typeName);
  },
  stateOf,
  onWhole: () => {
    whole = true;
    explore();
  },
});
const showEmpty = createEmpty(find("main"));

const where = new Where();
let filterable: FilterColumn[] = [];
/** Days can be counted from today. */
let countsDays = false;
let hasSaved = false;
const filterDialog = createFilterDialog({
  ask: (request) => {
    vscode.postMessage({ type: "filter", ...request });
  },
  onFilter: (column, condition) => {
    filterBy(where.with(written(), column, condition));
  },
  onError: (message) => {
    showError(message);
  },
});

let rows = new Rows([]);
let sort: TableRequest["sort"] = null;
/** The filter of the rows on screen: a half-typed one waits for Apply. */
let applied = "";
let id = 0;
let view: TableView = "rows";
/** The views whose numbers are not those of the filter, or were never read. */
const stale = new Set<TableView>(["rows", "explore"]);
/** The request that read the first rows on screen. */
let firstId = 0;
/** The dashboard counts every row, even of a big table. */
let whole = false;
let loading = false;
let fresh = false;
let hasMore = false;
/** How the last request of each view ended, and in how long. */
type Outcome = "done" | "failed" | "cancelled";
const ended: Record<TableView, { outcome: Outcome; elapsed: number }> = {
  rows: { outcome: "done", elapsed: 0 },
  explore: { outcome: "done", elapsed: 0 },
};
let startedAt = 0;
let matches: number[] | undefined;
let editing: Editing = { insert: false, key: [], automatic: [], allOrNothing: false, types: [] };
/** What tells the rows apart, even when they cannot be edited. */
let key: string[] = [];
/** The links with other tables, and the path of this one. */
let relations: Relation[] = [];
let path: string[] = [];
const edits = new Edits((index) => rows.get(index));
let readOnly = true;
/** Changes of a tab that was closed, until their rows are loaded. */
let restoring: Unsaved | null = null;
/** How many rows match the filter, once the user asked. */
let total: number | "counting" | undefined;
/** Waiting for the review or for the end of the save. */
let busy = false;

function load(fromStart: boolean, message = ""): void {
  fresh = fromStart;
  loading = true;
  hasMore = false;
  startedAt = performance.now();
  showError(message);
  const offset = fromStart ? 0 : rows.count;
  id++;
  if (fromStart) {
    firstId = id;
    total = undefined;
  }
  stale.delete("rows");
  const columns = fromStart ? [] : rows.columns;
  const more = fromStart && restoring ? { limit: restoring.rows } : {};
  vscode.postMessage({ type: "load", id, filter: applied, sort, offset, columns, ...more });
  showTools();
  showStatus();
}

function explore(): void {
  loading = true;
  startedAt = performance.now();
  showError("");
  stale.delete("explore");
  dashboard.wait();
  vscode.postMessage({ type: "explore", id: ++id, filter: applied, whole });
  showStatus();
}

/** Reads again what is on screen. The other view waits until it is shown. */
function reload(): void {
  showFilters();
  stale.add("rows").add("explore");
  if (view === "rows") {
    load(true);
  } else {
    explore();
  }
}

function show(next: TableView): void {
  if (view === next && !stale.has(next)) {
    return;
  }
  if (loading) {
    // One request at a time: what was being read is read again later.
    vscode.postMessage({ type: "cancel" });
    id++;
    loading = false;
    if (view === "explore" || fresh) {
      stale.add(view);
    } else {
      hasMore = true;
    }
  }
  view = next;
  document.body.classList.toggle("exploring", view === "explore");
  button("show-rows").ariaPressed = String(view === "rows");
  button("show-explore").ariaPressed = String(view === "explore");
  if (!stale.has(view)) {
    showError("");
    showStatus();
    viewer.draw();
  } else if (view === "explore") {
    explore();
  } else {
    load(true);
  }
}

/** From the dashboard: the condition goes where the user can read and change it. */
function filterBy(sql: string): void {
  if (!hasUnsaved()) {
    filter.value = sql;
    applied = sql;
    showFilter();
    reload();
  }
}

function finish(outcome: Outcome): void {
  loading = false;
  ended[view] = { outcome, elapsed: performance.now() - startedAt };
  if (view === "explore") {
    dashboard.finish();
  }
  showTools();
  showStatus();
}

/** What stands in for the rows, when there is none to show. */
function empty(): Empty | undefined {
  if (view === "explore") {
    return emptyDashboard();
  }
  if (source.count > 0) {
    return undefined;
  }
  const again = {
    label: "Try Again",
    run: () => {
      load(true);
    },
  };
  const { outcome } = ended.rows;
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
          text: `Only the ${number.format(rows.count)} loaded rows were searched. To search the whole table, use ${find(".language").textContent}.`,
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

function emptyDashboard(): Empty | undefined {
  const again = { label: "Try Again", run: explore };
  const { outcome } = ended.explore;
  if (loading) {
    return dashboard.columns === 0 ? { scene: "twirl", title: "Sizing up your table…" } : undefined;
  }
  if (outcome === "failed" && dashboard.known === 0) {
    return {
      scene: "broken",
      title: "The table could not be explored",
      text: "The error is above.",
      actions: [again],
    };
  }
  if (outcome === "cancelled" && dashboard.known === 0) {
    const text = "It was stopped before the first column.";
    return { scene: "coil", title: "Exploring cancelled", text, actions: [again] };
  }
  if (dashboard.rows !== 0) {
    return undefined;
  }
  if (applied.trim() === "") {
    const text = "There are no rows to explore yet.";
    return { scene: "tumbleweed", title: "Nothing but tumbleweed", text };
  }
  const clear = {
    label: "Clear Filter",
    run: () => {
      filterBy("");
    },
  };
  if (!dashboard.partial) {
    return { scene: "miss", title: "No row matches this filter", actions: [clear] };
  }
  const all = {
    label: "Read All Rows",
    run: () => {
      whole = true;
      explore();
    },
  };
  const text = "Only a sample of the table was read. Reading all of it may take a while.";
  return { scene: "miss", title: "No row of the sample matches", text, actions: [all, clear] };
}

/** The text of the field, which cannot show the line breaks of a condition written elsewhere. */
const written = (): string =>
  filter.value === applied.replaceAll(/[\r\n]/g, "") ? applied : filter.value;

function stateOf(column: string): "possible" | "set" | undefined {
  if (!filterable.some(({ name }) => name === column)) {
    return undefined;
  }
  return where.columns(applied).includes(column) ? "set" : "possible";
}

function filterColumn(name: string, typeName: string): void {
  const column = filterable.find((known) => known.name === name);
  if (column && !hasUnsaved()) {
    filterDialog.open(column, countsDays, typeName, where.answer(written(), name));
  }
}

function showFilters(): void {
  viewer.filters(stateOf);
  dashboard.showFilters();
}

/** Says that the typed filter is not the one of the rows on screen. */
function showFilter(): void {
  button("saved-filters").disabled = !hasSaved && filter.value.trim() === "";
  button("apply").classList.toggle("waiting", filter.value !== applied);
}

function loadMore(): void {
  load(false);
}

function showStatus(): void {
  showEmpty(empty());
  document.body.classList.toggle("working", loading);
  stop.hidden = !loading;
  button("export").hidden = view === "explore" || rows.count === 0;
  const count = button("count");
  count.hidden = view === "explore" || rows.count === 0 || typeof total === "number";
  // Every row is there: they are counted already.
  count.hidden ||= !hasMore && !loading && ended.rows.outcome === "done";
  count.textContent = total === "counting" ? "Stop Counting" : "Count All";
  for (const name of ["row-panel", "open-chart", "open-pivot", "format", "copy-as"]) {
    button(name).hidden = view === "explore" || source.count === 0;
  }
  button("copy-as").disabled = !viewer.area();
  formatter.draw();
  toolbar.draw();
  button("related").hidden = view === "explore" || source.count === 0 || relations.length === 0;
  button("related").disabled = related() === undefined;
  if (view === "explore") {
    more.hidden = true;
    const { known, columns } = dashboard;
    const progress = loading || known < columns ? `${String(known)} of ` : "";
    const read = `${progress}${plural(columns, "column")}${loading ? "" : " explored"}`;
    showFacts(status, read, loading ? "Counting…" : duration(ended[view].elapsed));
    return;
  }
  const loaded =
    typeof total === "number"
      ? `${number.format(rows.count)} of ${plural(total, "row")} loaded`
      : `${plural(rows.count, "row")}${hasMore || loading ? " loaded" : ""}`;
  const found =
    matches && `${number.format(matches.length)} of ${number.format(rows.count)} loaded rows match`;
  const selection = viewer.describe();
  showFacts(
    status,
    found ?? loaded,
    loading ? "Loading…" : total === "counting" ? "Counting…" : duration(ended[view].elapsed),
    ...(selection ? [selection] : []),
  );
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
  get absent() {
    return isDocuments() ? "missing" : undefined;
  },
  get: (index) => edits.row(idOf(index)),
  label: (index) => (idOf(index) < 0 ? "new" : number.format(idOf(index) + 1)),
  rowMark: (index) => edits.mark(idOf(index)),
  cellMark: (index, column) => (edits.isUpdated(idOf(index), column) ? "updated" : undefined),
  link: (index, column) => {
    const links = linksOf(index, rows.columns[column]?.name ?? null);
    return links.length > 0
      ? { text: invitation(links, path), guessed: links.every(({ guessed }) => guessed) }
      : undefined;
  },
};

/** The row of `edits` on a line of the grid. */
function idOf(index: number): number {
  const loaded = index - edits.added;
  return loaded < 0 ? -1 - index : (matches?.[loaded] ?? loaded);
}

/** Values of a row as it is on screen. What only the server knows leads nowhere, like NULL. */
const valuesOf = (index: number): (string | null)[] =>
  source.get(index).map((value) => value ?? null);

const linksOf = (index: number, column: string | null): Relation[] =>
  relations.length > 0 ? leading(relations, rows.columns, valuesOf(index), column) : [];

function follow(index: number, column: string | null): void {
  vscode.postMessage({ type: "follow", columns: rows.columns, row: valuesOf(index), column });
}

/** The selected row, if it is the only one and leads somewhere. */
function related(): number | undefined {
  const area = viewer.area();
  const alone = area && area.top === area.bottom;
  return alone && linksOf(area.top, null).length > 0 ? area.top : undefined;
}

const showLinks = (): void => {
  viewer.linked((column) => {
    const links = relations.filter(({ columns }) => columns.includes(column));
    return links.length > 0
      ? { text: hint(links, path), guessed: links.every(({ guessed }) => guessed) }
      : undefined;
  });
};

function copyAs(): void {
  const at = key.map((name) => rows.columns.findIndex((column) => column.name === name));
  vscode.postMessage(
    copyRequest(source, viewer.area(), {
      columns: at.flatMap((column) => rows.columns[column] ?? []),
      get(index) {
        const id = idOf(index);
        // The table does not have the new rows, nor a key that waits to be saved.
        if (id < 0 || at.some((column) => column < 0 || edits.isUpdated(id, column))) {
          return undefined;
        }
        return at.map((column) => rows.get(id)[column] ?? null);
      },
    }),
  );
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

/** What is under review must stay as it is, and so must rows that others are about to replace. */
const frozen = (): boolean => busy || (loading && fresh);

function canEdit(id: number, column: number): boolean {
  const isOpen = id < 0 || (editing.key.length > 0 && edits.mark(id) !== "deleted");
  return !frozen() && isOpen && fixed(id, column) === "";
}

/** Rows are documents: a field may be missing, and has the type of its value. */
const isDocuments = (): boolean => where.language === "mongodb";

/** Why nobody can change this cell, whatever the row. */
function fixed(id: number, column: number): string {
  const { name, typeName } = rows.columns[column] ?? { name: "", typeName: "" };
  if (isDocuments() && id >= 0 && editing.key.includes(name)) {
    return `The ${name} of a document never changes.`;
  }
  return editing.types.length === 0 || editing.types.includes(typeName)
    ? ""
    : `${name} (${typeName}) can only be changed in a MongoDB file.`;
}

const editable = (): boolean => editing.insert || editing.key.length > 0;

function whyLocked(): string {
  return readOnly
    ? "This connection is read-only: nothing was changed.\nTo change rows, edit the connection in the tree and clear Read-only."
    : "The rows of this table cannot be changed here.";
}

/** The context menu only offers what can be done. */
function showMenu(can: Record<string, boolean>): void {
  const context = { webviewSection: "grid", preventDefaultContextMenuItems: true, ...can };
  find(".scroller").dataset["vscodeContext"] = JSON.stringify(context);
}

/** What the selected cell can be filtered by, if it is alone. */
function valueFilter(): { column: FilterColumn; answer: Answer } | undefined {
  const [at, area] = [viewer.selected(), viewer.area()];
  if (!at || !area || area.top !== area.bottom || area.left !== area.right) {
    return undefined;
  }
  const value = source.get(at.row)[at.column];
  const column = filterable.find(({ name }) => name === rows.columns[at.column]?.name);
  if (!column || value === undefined || (value !== null && !column.equals)) {
    return undefined;
  }
  return {
    column,
    answer: { choice: value === null ? "null" : "equal", first: value ?? "", second: "" },
  };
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
  // These act on one row or one cell, and would seem to act on all that is selected.
  const { top, bottom, left, right } = viewer.area() ?? { top: 0, bottom: 0, left: 0, right: 0 };
  const oneRow = top === bottom;
  const oneCell = oneRow && left === right;
  const canSet = at !== undefined && oneCell && canEdit(idOf(at.row), at.column);
  const { count } = edits;
  find(".tools").inert = frozen();
  button("add").disabled = !editing.insert;
  button("copy").disabled = !editing.insert || id === undefined || !oneRow;
  button("delete").disabled = id === undefined || !oneRow || (id >= 0 && editing.key.length === 0);
  const deleted = id !== undefined && edits.mark(id) === "deleted";
  button("delete").title = button("delete").ariaLabel = deleted ? "Restore Row" : "Delete Row";
  button("delete").classList.toggle("on", deleted);
  button("set-null").disabled = !canSet;
  button("set-default").disabled = id === undefined || id >= 0 || !oneCell;
  const onlyAdds = isDocuments()
    ? "A time series only takes new documents."
    : "No primary key: rows can only be added.";
  const reason = at && oneCell ? fixed(idOf(at.row), at.column) : "";
  const locked = readOnly ? "" : "The rows of this table cannot be changed here.";
  find(".note").textContent = !editable() ? locked : editing.key.length === 0 ? onlyAdds : reason;
  const open = editable() && !frozen();
  showMenu({
    canWrite: open && at !== undefined && canEdit(idOf(at.row), at.column),
    canSetNull: open && at !== undefined && canEdit(idOf(at.row), at.column),
    canDuplicate: open && !button("copy").disabled,
    canDelete: open && !button("delete").disabled && !deleted,
    canRestore: open && deleted,
    canFilter: valueFilter() !== undefined,
  });
  button("undo").disabled = !edits.canUndo;
  button("redo").disabled = !edits.canRedo;
  const pending = find(".pending");
  if (count === 0 && pending.contains(document.activeElement)) {
    find(".scroller").focus();
  }
  pending.hidden = count === 0;
  button("review").textContent = `Review ${plural(count, "Change")}`;
  panel.draw();
}

function edited(): void {
  showError("");
  tellUnsaved();
  showTools();
  showStatus();
  viewer.draw();
}

/** So that nothing is lost when the tab closes. */
function tellUnsaved(): void {
  const unsaved = {
    filter: applied,
    sort,
    rows: rows.count,
    changes: edits.changes(rows.columns),
  };
  vscode.postMessage({ type: "pending", unsaved: edits.count > 0 ? unsaved : null });
}

/** Once their rows are loaded. */
function restore({ changes }: Unsaved): void {
  const lost = edits.restore(changes, rows.columns, rows.count);
  edited();
  const back = changes.length - lost;
  showMessage(
    errorBox,
    lost > 0 ? "warning" : "ok",
    lost > 0
      ? `${plural(back, "change")} of ${number.format(changes.length)} put back.\nThe other rows were changed or deleted since.`
      : "Your changes are back.",
  );
}

/** All of them or none. From a new row, the rows that are missing are added. */
function writeCells(area: Area, cells: (string | null)[][]): void {
  // Read-only, or not now.
  if (frozen() || !editable()) {
    if (!frozen()) {
      showMessage(errorBox, "warning", whyLocked());
    }
    return;
  }
  const one = cells.length === 1 && cells[0]?.length === 1;
  const isNew = !one && area.top < edits.added;
  const bottom = one ? area.bottom : area.top + cells.length - 1;
  const written = new Map<number, Value[]>();
  for (let index = area.top; index <= bottom; index++) {
    const id = isNew ? -1 - index : idOf(index);
    const adds = isNew && index >= edits.added;
    const row = adds ? rows.columns.map((): Value => undefined) : [...edits.row(id)];
    const values = one
      ? Array<string | null>(area.right - area.left + 1).fill(cells[0]?.[0] ?? null)
      : (cells[index - area.top] ?? []);
    const fits = (isNew || index < source.count) && area.left + values.length <= row.length;
    if (!fits) {
      const size = `${plural(cells.length, "row")} × ${plural(values.length, "column")}`;
      const message = `Nothing was pasted: ${size} do not fit from this cell.`;
      showMessage(errorBox, "warning", message);
      return;
    }
    if (!values.every((_, at) => canEdit(id, area.left + at))) {
      const message = "Nothing was changed: some of these cells cannot be edited.";
      showMessage(errorBox, "warning", message);
      return;
    }
    values.forEach((value, at) => {
      const column = area.left + at;
      row[column] = value === null ? null : withBreaks(row[column], value);
    });
    written.set(id, row);
  }
  edits.write(written);
  edited();
}

function addRow(row: Value[]): void {
  viewer.select(-1 - edits.add(row), 0);
  edited();
  find(".scroller").focus();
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
    case "open":
      find(".views").hidden = !data.canExplore;
      for (const place of document.querySelectorAll<HTMLElement>(".place, .where")) {
        place.title = data.address;
        const table = place.classList.contains("where") ? ` / ${data.table}` : "";
        place.querySelector("span")?.replaceChildren(data.place + table);
        const colour = place.querySelector<HTMLElement>(".colour");
        if (colour) {
          colour.dataset["colour"] = data.colour ?? "";
        }
      }
      // An open tab may get its own changes back: it has them.
      if (data.unsaved && edits.count === 0) {
        restoring = data.unsaved;
        filter.value = applied = restoring.filter;
        ({ sort } = restoring);
        search.value = "";
        showFilter();
        stale.add("rows").add("explore");
        show("rows");
        return;
      }
      where.language = data.language;
      if (data.language === "mongodb") {
        find(".language").textContent = "FIND";
        filter.placeholder = '{ status: "paid", amount: { $gt: 100 } }';
        button("set-default").textContent = "Leave Out";
        button("set-default").title = "Leave this field out of the new document";
      }
      if (data.filter !== null) {
        if (hasUnsaved()) {
          return;
        }
        filter.value = applied = data.filter;
        search.value = "";
        showFilter();
        showFilters();
        stale.add("rows").add("explore");
      }
      show(data.canExplore ? data.view : "rows");
      return;
    case "review":
      find("#review-title").textContent = `Review ${plural(edits.count, "Change")}`;
      showCompared();
      find(".sql").textContent = data.sql;
      button("save").disabled = false;
      button("back").disabled = false;
      dialog.showModal();
      // Not its SQL, which would get a focus ring before any key.
      dialog.focus();
      return;
    case "saved": {
      const lost = edits.saved(data.error === null ? undefined : data.applied);
      settle();
      const again = `\n${plural(lost, "change")} of loaded rows must be made again.`;
      load(true, (data.error ?? "") + (lost > 0 ? again : ""));
      return;
    }
    case "refused":
      settle();
      showError(data.message);
      return;
    case "editing":
      if (data.id === firstId) {
        ({ editing, key, readOnly } = data);
        const { label, reason = "" } = data.mode;
        const mode = find(".mode");
        mode.innerHTML = icon(readOnly ? "lock" : "unlock");
        mode.append(` ${label.charAt(0).toUpperCase()}${label.slice(1)}`);
        mode.classList.toggle("quiet", readOnly && reason === "");
        mode.title = readOnly
          ? `${reason && `${reason}\n`}To change rows, edit the connection in the tree and clear Read-only`
          : "";
        find(".tools").hidden = false;
        for (const part of document.querySelectorAll<HTMLElement>(".tools .group")) {
          part.hidden = !editable();
        }
        showTools();
        showStatus();
      }
      return;
    case "counted":
      if (data.id === firstId && total === "counting") {
        total = data.rows === null ? undefined : Number(data.rows);
        // The last page was full, and nothing comes after it.
        hasMore &&= total === undefined || total > rows.count;
        if (data.error !== "") {
          showError(data.error);
        }
        showStatus();
      }
      return;
    case "relations":
      ({ relations, path } = data);
      showLinks();
      showStatus();
      viewer.draw();
      return;
    case "filters":
      ({ columns: filterable, days: countsDays } = data);
      showFilters();
      return;
    case "filtered":
      filterDialog.answer(data.id, data.filter, data.error);
      return;
    case "savedFilters":
      hasSaved = data.some;
      showFilter();
      return;
    case "formatted":
      formatter.answer(data);
      return;
    case "formats":
      formatter.keep(data.formats);
      return;
    case "useFilter":
      filterBy(data.filter);
      return;
    case "copyAs":
      copyAs();
      return;
    case "setNull": {
      const area = viewer.area();
      if (area) {
        writeCells(area, [[null]]);
      }
      return;
    }
    case "duplicateRow":
      button("copy").click();
      return;
    case "deleteRow":
      button("delete").click();
      return;
    case "filterByValue": {
      const by = valueFilter();
      if (by && !hasUnsaved()) {
        filterDialog.apply(by.column, by.answer);
      }
      return;
    }
    case "askColumn":
      if (view === "rows") {
        toolbar.goToColumn();
      }
      return;
    case "goToColumn":
    case "buttons":
      toolbar.answer(data);
      return;
    case "preview":
      button("keep").hidden = !data.on;
      return;
    case "json":
      panel.showJson(data);
      return;
    case "places":
      panel.showPlaces(data);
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
  if (data.type === "exploring") {
    dashboard.start(data.exploration, applied.trim() !== "");
    showStatus();
    return;
  }
  if (data.type === "explored") {
    dashboard.add(data.index, data.parts);
    showStatus();
    return;
  }
  if (data.type === "rows") {
    if (fresh && data.columns) {
      fresh = false;
      const before = rows.columns;
      // A server may leave the columns out when there is no row.
      rows = new Rows(data.columns.length > 0 ? data.columns : before);
      rows.add(data.rows, data.count, data.missing);
      searchRows();
      if (JSON.stringify(before) === JSON.stringify(rows.columns)) {
        viewer.replace(source);
      } else {
        viewer.show(source);
        formatter.show();
      }
      viewer.sorted(sort?.column, sort?.descending ?? false);
      showLinks();
      showFilters();
      // Hidden until now, the grid could not have the keyboard.
      if (document.hasFocus() && document.activeElement === document.body) {
        find(".scroller").focus();
      }
    } else {
      rows.add(data.rows, data.count, data.missing);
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
  if (data.type === "done" && view === "rows" && restoring) {
    const unsaved = restoring;
    restoring = null;
    restore(unsaved);
  }
});

const shown = (value: Shown): HTMLElement => {
  const box = document.createElement("span");
  // As in the grid: an empty text is not NULL.
  box.className = value == null || value === "" ? "null" : "";
  box.textContent = value === undefined ? "missing" : value === null ? "NULL" : value || "empty";
  return box;
};

function showCompared(): void {
  const { values, more } = compared(edits.changes(rows.columns), key);
  const box = find(".compared");
  box.hidden = values.length === 0;
  const cells = values.flatMap(({ row, column, before, after }, index) => {
    const name = document.createElement("span");
    name.className = "row-name";
    name.textContent = values[index - 1]?.row === row ? "" : row;
    const label = document.createElement("span");
    label.textContent = column;
    const arrow = document.createElement("span");
    arrow.innerHTML = icon("go");
    const [old, next] = [shown(before), shown(after)];
    old.classList.add("before");
    next.classList.add("after");
    return [name, label, old, arrow, next];
  });
  box.replaceChildren(...cells);
  if (more > 0) {
    const rest = document.createElement("p");
    rest.textContent = `And ${plural(more, "other value")}, in the SQL below.`;
    box.append(rest);
  }
}

find("form").addEventListener("submit", (event) => {
  event.preventDefault();
  if (!hasUnsaved()) {
    applied = filter.value;
    showFilter();
    reload();
  }
});
find(".refresh").addEventListener("click", () => {
  if (view === "explore") {
    // The changes that wait are in the other view, which stays as it is.
    explore();
  } else if (!hasUnsaved()) {
    reload();
  }
});
button("keep").addEventListener("click", () => {
  vscode.postMessage({ type: "keep" });
  find(".scroller").focus();
});
button("show-rows").addEventListener("click", () => {
  show("rows");
});
button("show-explore").addEventListener("click", () => {
  show("explore");
});
button("copy-as").addEventListener("click", copyAs);
button("saved-filters").addEventListener("click", () => {
  vscode.postMessage({ type: "savedFilters", filter: written() });
});
button("export").addEventListener("click", () => {
  // They are not in the table yet.
  if (!hasUnsaved()) {
    vscode.postMessage({ type: "export", filter: applied, sort });
  }
});
button("related").addEventListener("click", () => {
  const row = related();
  if (row !== undefined) {
    follow(row, null);
  }
});
more.addEventListener("click", loadMore);
button("count").addEventListener("click", () => {
  if (total === "counting") {
    total = undefined;
    vscode.postMessage({ type: "stopCount" });
  } else {
    total = "counting";
    vscode.postMessage({ type: "count", id: firstId, filter: applied });
  }
  showStatus();
});
stop.addEventListener("click", () => {
  vscode.postMessage({ type: "cancel" });
  if (view === "rows") {
    hasMore = false;
  } else {
    // The next time, back to what is quick.
    whole = false;
  }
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
  edits.set([row], column, null);
});
onSelected("set-default", (row, column) => {
  edits.set([row], column, undefined);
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
  const at = viewer.selected();
  if (event.key === "F12" && !typing && view === "rows" && at && related() !== undefined) {
    event.preventDefault();
    const column = rows.columns[at.column]?.name ?? null;
    follow(at.row, linksOf(at.row, column).length > 0 ? column : null);
  }
  if ((event.metaKey || event.ctrlKey) && event.key.toLowerCase() === "z" && !typing && !busy) {
    event.preventDefault();
    // A disabled button does nothing.
    button(event.shiftKey ? "redo" : "undo").click();
  }
});

function settle(): void {
  busy = false;
  dialog.close();
  tellUnsaved();
  showTools();
}
button("review").addEventListener("click", () => {
  busy = true;
  showError("");
  showTools();
  vscode.postMessage({
    type: "review",
    columns: rows.columns,
    changes: edits.changes(rows.columns),
  });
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
onFocus((focused) => {
  vscode.postMessage({ type: "focus", focused });
});
vscode.postMessage({ type: "ready" });
