import type { Combination, CombinedSource, FromCombine, Keep, ToCombine } from "../src/messages.ts";
import { guessPairs, joinColumns, originName, stackColumns } from "./combining.ts";
import { find, icon, showMessage } from "./ui.ts";

declare function acquireVsCodeApi(): { postMessage(message: FromCombine): void };
const vscode = acquireVsCodeApi();

type Mode = Combination["type"];
type Join = Extract<Combination, { type: "join" }>;
type Stack = Extract<Combination, { type: "stack" }>;

const HINTS = {
  join: "Side by side: each row of the first gets the rows of the second that match it.",
  stack: "One after the other: the rows of the first, then those of the next ones.",
};

document.body.innerHTML = `
<form>
  <header>
    <h1>Join or Stack</h1>
    <div class="modes" role="group" aria-label="How the rows go together">
      <button type="button" class="quiet" data-mode="join">Join</button>
      <button type="button" class="quiet" data-mode="stack">Stack</button>
    </div>
    <p class="hint muted"></p>
  </header>
  <div class="settings" hidden>
    <section class="sources">
      <h2>Sources</h2>
      <ol></ol>
      <button type="button" class="add secondary">${icon("add")} Add Source…</button>
    </section>
    <section class="join">
      <h2>Rows match when these are the same</h2>
      <div class="pairs"></div>
      <button type="button" class="pair secondary">${icon("add")} Add Columns</button>
      <label class="keep">Keep
        <span class="select"><select></select>${icon("chevron")}</span>
      </label>
      <h2>Columns to show</h2>
      <div class="picks"></div>
    </section>
    <section class="stack">
      <h2>Columns</h2>
      <div class="scroller" tabindex="0"><table><thead><tr></tr></thead><tbody></tbody></table></div>
      <label class="check"><input type="checkbox" name="distinct"> Leave out rows that come again</label>
      <label class="check"><input type="checkbox" name="origin"> Add a column that says which source a row comes from</label>
    </section>
  </div>
  <div class="buttons" hidden>
    <button type="submit" class="run"></button>
    <button type="button" class="stop secondary" hidden>Cancel</button>
  </div>
  <div class="result"><div role="status" hidden></div></div>
</form>`;

const result = find(".result > div");
const settings = find(".settings");
const runButton = find<HTMLButtonElement>(".run");
const keep = find<HTMLSelectElement>(".keep select");
const distinct = find<HTMLInputElement>("[name=distinct]");
const origin = find<HTMLInputElement>("[name=origin]");

let sources: CombinedSource[] = [];
let mode: Mode = "join";
let pairs: Join["on"] = [];
let columns: (Join["columns"][number] & { shown: boolean })[] = [];
let stacked: Stack["columns"] = [];
let busy: "" | "asking" | "reading" = "asking";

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

/** A list of the columns of a source, with `none` for no column. */
function columnList(
  source: CombinedSource,
  value: number | null,
  label: string,
  choose: (column: number | null) => void,
  none?: string,
): HTMLElement {
  const box = element("span", "", "select");
  const select = element("select");
  select.ariaLabel = label;
  if (none !== undefined) {
    select.append(new Option(none, ""));
  }
  select.append(
    ...source.columns.map(
      ({ name, typeName }, at) => new Option(`${name} ${typeName}`, String(at)),
    ),
  );
  select.value = value === null ? "" : String(value);
  select.addEventListener("change", () => {
    choose(select.value === "" ? null : Number(select.value));
    show();
  });
  box.append(select);
  box.insertAdjacentHTML("beforeend", icon("chevron"));
  return box;
}

function removeButton(label: string, remove: () => void): HTMLElement {
  const button = element("button", "", "quiet square");
  button.type = "button";
  button.title = button.ariaLabel = label;
  button.innerHTML = icon("close");
  button.addEventListener("click", remove);
  return button;
}

function check(label: string, checked: boolean, change: (checked: boolean) => void): HTMLElement {
  const box = element("label", "", "check");
  const input = element("input");
  input.type = "checkbox";
  input.checked = checked;
  input.addEventListener("change", () => {
    change(input.checked);
    show();
  });
  box.append(input, element("span", label));
  return box;
}

function ask(message: FromCombine): void {
  busy = "asking";
  showMessage(result, "ok", "");
  vscode.postMessage(message);
  show();
}

function drawSources(): void {
  const lines = sources.map(({ name, connection, readOnly, header }, at) => {
    const line = element("li");
    const text = element("span", name, "name");
    text.append(element("span", ` · ${connection}`, "muted"));
    if (!readOnly) {
      text.insertAdjacentHTML(
        "beforeend",
        ` <span class="writes">${icon("unlock")} read-write</span>`,
      );
    }
    line.append(text);
    if (header !== null) {
      line.append(
        check("The first line holds the names", header, (header) => {
          ask({ type: "header", source: at, header });
        }),
      );
    }
    if (sources.length > 2) {
      line.append(
        removeButton(`Remove ${name}`, () => {
          ask({ type: "remove", source: at });
        }),
      );
    }
    return line;
  });
  find(".sources ol").replaceChildren(...lines);
}

function drawPairs(): void {
  const [left, right] = sources;
  if (!left || !right) {
    return;
  }
  const lines = pairs.map((pair, at) => {
    const line = element("div");
    line.append(
      columnList(left, pair.left, `Column of ${left.name}`, (column) => {
        pair.left = column ?? 0;
      }),
      element("span", "="),
      columnList(right, pair.right, `Column of ${right.name}`, (column) => {
        pair.right = column ?? 0;
      }),
    );
    if (pairs.length > 1) {
      line.append(
        removeButton("Remove these columns", () => {
          pairs.splice(at, 1);
          drawPairs();
          show();
        }),
      );
    }
    return line;
  });
  find(".pairs").replaceChildren(...lines);
}

function drawPicks(): void {
  const groups = sources.slice(0, 2).map(({ name }, source) => {
    const group = element("fieldset");
    const own = columns.filter((column) => column.source === source);
    const all = check(
      name,
      own.every(({ shown }) => shown),
      (checked) => {
        for (const column of own) {
          column.shown = checked;
        }
        for (const input of group.querySelectorAll("input")) {
          input.checked = checked;
        }
      },
    );
    const legend = element("legend");
    legend.append(all);
    group.append(
      legend,
      ...own.map((column) =>
        check(column.name, column.shown, (checked) => {
          column.shown = checked;
          const box = all.querySelector("input");
          if (box) {
            box.checked = own.every(({ shown }) => shown);
          }
        }),
      ),
    );
    return group;
  });
  find(".picks").replaceChildren(...groups);
}

function drawStack(): void {
  const heads = ["Name", ...sources.map(({ name }) => name)].map((name) => {
    const head = element("th", name);
    head.scope = "col";
    return head;
  });
  find(".stack thead tr").replaceChildren(...heads);
  const rows = stacked.map((column) => {
    const row = element("tr");
    const cells = sources.map((source, at) => {
      const cell = element("td");
      const label = `${column.name} in ${source.name}`;
      const choose = (index: number | null): void => {
        column.from[at] = index;
      };
      cell.append(columnList(source, column.from[at] ?? null, label, choose, "NULL"));
      return cell;
    });
    row.append(element("td", column.name), ...cells);
    return row;
  });
  find(".stack tbody").replaceChildren(...rows);
}

/** What the sidecar would do. Undefined while something is missing. */
function chosen(): Combination | undefined {
  if (mode === "join") {
    const shown = columns
      .filter(({ shown }) => shown)
      .map(({ name, source, column }) => ({ name, source, column }));
    return pairs.length > 0 && shown.length > 0
      ? { type: "join", keep: keep.value as Keep, on: pairs, columns: shown }
      : undefined;
  }
  const used = stacked.filter(({ from }) => from.some((column) => column !== null));
  const name = originName(used.map(({ name }) => name));
  return used.length > 0
    ? {
        type: "stack",
        columns: used,
        distinct: distinct.checked,
        origin: origin.checked ? name : null,
      }
    : undefined;
}

function show(): void {
  for (const button of document.querySelectorAll<HTMLButtonElement>("[data-mode]")) {
    const own = button.dataset.mode as Mode;
    button.ariaPressed = String(own === mode);
    button.disabled = busy !== "" || (own === "join" && sources.length > 2);
    button.title = own === "join" && sources.length > 2 ? "A join takes two sources" : "";
  }
  find(".hint").textContent = HINTS[mode];
  find(".join").hidden = mode !== "join";
  find(".stack").hidden = mode !== "stack";
  find(".add").hidden = mode !== "stack";
  settings.inert = busy !== "";
  runButton.textContent = mode === "join" ? "Join" : "Stack";
  runButton.disabled = busy !== "" || !chosen();
  find(".stop").hidden = busy !== "reading";
}

for (const button of document.querySelectorAll<HTMLButtonElement>("[data-mode]")) {
  button.addEventListener("click", () => {
    mode = button.dataset.mode as Mode;
    showMessage(result, "ok", "");
    show();
  });
}
find(".add").addEventListener("click", () => {
  ask({ type: "add" });
});
find(".pair").addEventListener("click", () => {
  pairs.push({ left: 0, right: 0 });
  drawPairs();
  show();
});
find(".stop").addEventListener("click", () => {
  vscode.postMessage({ type: "cancel" });
});
find("form").addEventListener("submit", (event) => {
  event.preventDefault();
  const how = chosen();
  if (how) {
    busy = "reading";
    showMessage(result, "busy", "Reading the rows…");
    vscode.postMessage({ type: "combine", how });
    show();
  }
});

function open(next: CombinedSource[]): void {
  sources = next;
  if (sources.length > 2) {
    mode = "stack";
  }
  const [left, right] = sources;
  if (left && right) {
    const guessed = guessPairs(left, right);
    pairs = guessed.length > 0 ? guessed : [{ left: 0, right: 0 }];
    const rows = {
      matched: "only rows that match",
      left: `all rows of ${left.name}`,
      right: `all rows of ${right.name}`,
      all: "all rows of both",
    };
    const kept = keep.value || "matched";
    keep.replaceChildren(...Object.entries(rows).map(([value, text]) => new Option(text, value)));
    keep.value = kept;
  }
  columns = joinColumns(sources.slice(0, 2)).map((column) => ({ ...column, shown: true }));
  stacked = stackColumns(sources);
  drawSources();
  drawPairs();
  drawPicks();
  drawStack();
  settings.hidden = false;
  find(".buttons").hidden = false;
}

window.addEventListener("message", ({ data }: MessageEvent<ToCombine>) => {
  switch (data.type) {
    case "sources":
      open(data.sources);
      break;
    case "progress":
      if (busy === "reading") {
        const rows = data.rows.map(
          (count, at) => `${count.toLocaleString("en-US")} of ${sources[at]?.name ?? ""}`,
        );
        showMessage(result, "busy", `Rows read: ${rows.join(", ")}`);
      }
      return;
    case "done":
      showMessage(result, "ok", "The rows are in the Results panel.");
      break;
    case "cancelled":
      showMessage(result, "warning", "Cancelled.");
      break;
    case "refused":
      // A box may show what was not done.
      drawSources();
      showMessage(result, "error", data.message);
      break;
  }
  busy = "";
  show();
});

show();
vscode.postMessage({ type: "ready" });
