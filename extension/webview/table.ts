import type { FromTable, TableRequest, ToTable } from "../src/messages.ts";
import { Rows } from "./rows.ts";
import { createViewer, duration, find, number, plural, type Source } from "./viewer.ts";

declare function acquireVsCodeApi(): { postMessage(message: FromTable): void };
const vscode = acquireVsCodeApi();

document.body.innerHTML = `
<header>
  <button class="refresh secondary">Refresh</button>
  <form>
    <label>WHERE <input class="filter" spellcheck="false" placeholder="amount > 100 AND name LIKE 'A%'"></label>
    <button>Apply</button>
  </form>
  <input class="search" type="search" aria-label="Search loaded rows" placeholder="Search loaded rows">
</header>
<div class="error text" role="alert" hidden></div>
<main></main>
<footer>
  <span class="status" role="status"></span>
  <button class="more secondary" hidden>Load More</button>
  <button class="stop secondary" hidden>Cancel</button>
</footer>`;

const filter = find<HTMLInputElement>(".filter");
const search = find<HTMLInputElement>(".search");
const status = find(".status");
const more = find(".more");
const stop = find(".stop");
const errorBox = find(".error");
const viewer = createViewer(find("main"), {
  onSort: (column) => {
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
});

let rows = new Rows([]);
let sort: TableRequest["sort"] = null;
/** The filter of the rows on screen: a half-typed one waits for Apply. */
let applied = "";
let id = 0;
let loading = false;
let fresh = false;
let hasMore = false;
let startedAt = 0;
let elapsed = 0;
let matches: number[] | undefined;

function load(fromStart: boolean): void {
  fresh = fromStart;
  loading = true;
  hasMore = false;
  startedAt = performance.now();
  errorBox.hidden = true;
  const offset = fromStart ? 0 : rows.count;
  vscode.postMessage({ type: "load", id: ++id, filter: applied, sort, offset });
  showStatus();
}

function finish(): void {
  loading = false;
  elapsed = performance.now() - startedAt;
  showStatus();
}

function showStatus(): void {
  const loaded = `${plural(rows.count, "row")}${hasMore || loading ? " loaded" : ""}`;
  const found =
    matches && `${number.format(matches.length)} of ${number.format(rows.count)} loaded rows match`;
  status.textContent = `${found ?? loaded} · ${loading ? "Loading…" : duration(elapsed)}`;
  stop.hidden = !loading;
  more.hidden = !hasMore || loading;
}

/** The rows that contain the searched text, or all of them. */
function source(): Source {
  const text = search.value.toLowerCase();
  matches = undefined;
  if (text === "") {
    return rows;
  }
  const found: number[] = [];
  for (let index = 0; index < rows.count; index++) {
    if (rows.get(index).some((value) => value?.toLowerCase().includes(text))) {
      found.push(index);
    }
  }
  matches = found;
  return {
    columns: rows.columns,
    count: found.length,
    get: (index) => rows.get(found[index] ?? -1),
    position: (index) => found[index] ?? 0,
  };
}

window.addEventListener("message", ({ data }: MessageEvent<ToTable>) => {
  if (data.id !== id || !loading) {
    return;
  }
  if (data.type === "rows") {
    if (fresh && data.columns) {
      fresh = false;
      const before = rows.columns;
      // A server may leave the columns out when there is no row.
      rows = new Rows(data.columns.length > 0 ? data.columns : before);
      rows.add(data.rows, data.count);
      if (JSON.stringify(before) === JSON.stringify(rows.columns)) {
        viewer.replace(source());
      } else {
        viewer.show(source());
      }
      viewer.sorted(sort?.column, sort?.descending ?? false);
    } else {
      rows.add(data.rows, data.count);
      if (matches) {
        viewer.replace(source());
      } else {
        viewer.draw();
      }
    }
    showStatus();
    return;
  }
  if (data.type === "done") {
    hasMore = data.more;
  } else {
    errorBox.textContent = data.message;
    errorBox.hidden = false;
  }
  finish();
  viewer.draw();
});

find("form").addEventListener("submit", (event) => {
  event.preventDefault();
  applied = filter.value;
  load(true);
});
find(".refresh").addEventListener("click", () => {
  load(true);
});
more.addEventListener("click", () => {
  load(false);
});
stop.addEventListener("click", () => {
  vscode.postMessage({ type: "cancel" });
  hasMore = false;
  finish();
});
search.addEventListener("input", () => {
  viewer.replace(source());
  showStatus();
});
load(true);
