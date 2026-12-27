import type { FromImport, ImportSettings, ToImport } from "../src/messages.ts";
import { fieldType, matchColumns, tableName } from "./mapping.ts";
import { find, icon, showMessage } from "./ui.ts";

declare function acquireVsCodeApi(): { postMessage(message: FromImport): void };
const vscode = acquireVsCodeApi();

document.body.innerHTML = `
<form>
  <header>
    <h1></h1>
    <p class="where"><span></span> ${icon("unlock")} read-write</p>
  </header>
  <section class="options">
    <label class="sheet" hidden>Sheet
      <span class="select"><select></select>${icon("chevron")}</span>
    </label>
    <label class="name" hidden><span>Name of the table</span> <input required spellcheck="false"></label>
    <label class="check header" hidden><input type="checkbox"> The first line holds the names</label>
    <label class="check empty"><input type="checkbox"> Empty texts are NULL</label>
  </section>
  <section class="columns" hidden>
    <h2>Columns</h2>
    <table><thead><tr></tr></thead><tbody></tbody></table>
  </section>
  <div class="buttons">
    <button type="submit" class="review" disabled>Review SQL</button>
    <button type="button" class="open secondary" hidden>Open Table</button>
  </div>
  <div class="result"><div role="status" hidden></div></div>
  <section class="preview" hidden>
    <h2></h2>
    <div class="scroller" tabindex="0"><table><thead><tr></tr></thead><tbody></tbody></table></div>
  </section>
</form>
<dialog aria-labelledby="review-title" tabindex="-1">
  <h2 id="review-title">Review the import</h2>
  <div class="sql" tabindex="0"></div>
  <div class="note"><div></div></div>
  <div class="buttons">
    <button class="back secondary">Back</button>
    <button class="run">Import</button>
  </div>
</dialog>`;

type Opened = Extract<ToImport, { type: "open" }>;
type Source = Extract<ToImport, { type: "source" }>;

const form = find<HTMLFormElement>("form");
const dialog = find<HTMLDialogElement>("dialog");
const result = find(".result > div");
const note = find(".note > div");
const reviewButton = find<HTMLButtonElement>(".review");
const openButton = find<HTMLButtonElement>(".open");
const sheet = find<HTMLSelectElement>(".sheet select");
const header = find<HTMLInputElement>(".header input");
const nameInput = find<HTMLInputElement>(".name input");
const emptyIsNull = find<HTMLInputElement>(".empty input");

let opened: Opened | undefined;
let source: Source | undefined;
/** Reads what the user chose for each column of the table, in order. */
let choices: (() => { name: string; typeName: string; from: number } | undefined)[] = [];
let busy = false;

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

function showValue(cell: HTMLElement, value: string | null | undefined): void {
  cell.textContent = value ?? "NULL";
  cell.classList.toggle("null", value === null || value === undefined);
}

/** The first values of a column of the source. */
function examples(index: number): HTMLElement {
  const cell = element("td", "", "examples");
  const values = source?.rows.map((row) => row[index]).filter((value) => value) ?? [];
  cell.textContent = values.slice(0, 3).join(", ");
  return cell;
}

function heads(...names: string[]): HTMLElement[] {
  return names.map((name) => {
    const head = element("th", name);
    head.scope = "col";
    return head;
  });
}

/** A new table, or documents: every column of the source, with a name and a type to change. */
function newColumns({ columns, types }: Source): HTMLElement[] {
  find(".columns thead tr").replaceChildren(...heads("Column", "Name", "Type", "First values"));
  return columns.map((column, index) => {
    const row = element("tr");
    const label = element("label", "", "check");
    const check = element("input");
    check.type = "checkbox";
    check.checked = true;
    label.append(check, element("span", column.name));
    const field = (value: string, what: string): HTMLInputElement => {
      const input = element("input");
      input.value = value;
      input.required = true;
      input.spellcheck = false;
      input.ariaLabel = `${what} of ${column.name}`;
      return input;
    };
    const name = field(column.name, "Name");
    const known = opened?.columns ?? [];
    const type = field(fieldType(column.name, types[index] ?? "", known), "Type");
    type.classList.add("type");
    check.addEventListener("change", () => {
      name.disabled = type.disabled = !check.checked;
    });
    for (const part of [label, name, type]) {
      const cell = element("td");
      cell.append(part);
      row.append(cell);
    }
    row.append(examples(index));
    choices.push(() =>
      check.checked ? { name: name.value, typeName: type.value, from: index } : undefined,
    );
    return row;
  });
}

/** A table that exists: what each of its columns gets. */
function knownColumns({ columns }: Source, table: Opened["columns"]): HTMLElement[] {
  find(".columns thead tr").replaceChildren(...heads("Column", "Gets", "First values"));
  const names = columns.map(({ name }) => name);
  const matches = matchColumns(
    table.map(({ name }) => name),
    names,
  );
  return table.map(({ name, typeName }, index) => {
    const row = element("tr");
    const title = element("td", name);
    title.append(" ", element("span", typeName, "muted"));
    const box = element("span", "", "select");
    const select = element("select");
    select.ariaLabel = `What ${name} gets`;
    select.append(
      new Option("Its default value", "-1"),
      ...names.map((name, at) => new Option(name, String(at))),
    );
    select.value = String(matches[index] ?? -1);
    box.append(select);
    box.insertAdjacentHTML("beforeend", icon("chevron"));
    const cell = element("td");
    cell.append(box);
    let values = examples(Number(select.value));
    select.addEventListener("change", () => {
      const next = examples(Number(select.value));
      values.replaceWith(next);
      values = next;
    });
    row.append(title, cell, values);
    choices.push(() => {
      const from = Number(select.value);
      return from < 0 ? undefined : { name, typeName, from };
    });
    return row;
  });
}

function showPreview({ columns, rows }: Source): void {
  find(".preview").hidden = false;
  find(".preview h2").textContent =
    rows.length === 0 ? "There are no rows in it" : `First rows of ${source?.name ?? ""}`;
  find(".preview thead tr").replaceChildren(...heads(...columns.map(({ name }) => name)));
  const lines = rows.map((row) => {
    const line = element("tr");
    for (const value of row) {
      const cell = element("td");
      showValue(cell, value);
      line.append(cell);
    }
    return line;
  });
  find(".preview tbody").replaceChildren(...lines);
}

function showSource(next: Source): void {
  const isNew = source === undefined;
  source = next;
  sheet.replaceChildren(...next.tables.map((name, index) => new Option(name, String(index))));
  sheet.value = String(next.table);
  find(".sheet").hidden = next.tables.length < 2;
  find(".header").hidden = next.header === null;
  header.checked = next.header ?? false;
  if (isNew) {
    nameInput.value = next.tables.length < 2 ? tableName(next.name) : "";
  }
  if (next.tables.length > 1) {
    nameInput.value = next.tables[next.table] ?? "";
  }
  choices = [];
  // Nothing declares the fields of a collection: any can be added.
  const isFree = opened?.create === true || opened?.language === "mongodb";
  const rows = isFree ? newColumns(next) : knownColumns(next, opened?.columns ?? []);
  find(".columns tbody").replaceChildren(...rows);
  find(".columns").hidden = false;
  showPreview(next);
  showButtons();
}

function settings(): ImportSettings {
  const chosen = choices.map((read) => read()).filter((choice) => choice !== undefined);
  return {
    name: nameInput.value,
    columns: chosen.map(({ name, typeName }) => ({ name, typeName })),
    from: chosen.map(({ from }) => from),
    emptyIsNull: emptyIsNull.checked,
  };
}

function showButtons(): void {
  const nothing = !source || source.rows.length === 0 || settings().columns.length === 0;
  reviewButton.disabled = busy || nothing;
  for (const section of document.querySelectorAll<HTMLElement>("section:not(.preview)")) {
    section.inert = busy;
  }
}

function wait(text: string): void {
  busy = true;
  openButton.hidden = true;
  showMessage(result, "busy", text);
  showButtons();
}

function reread(): void {
  wait("Reading…");
  const chosen = source?.header === null ? null : header.checked;
  vscode.postMessage({ type: "source", table: Number(sheet.value), header: chosen });
}

sheet.addEventListener("change", reread);
header.addEventListener("change", reread);
form.addEventListener("input", () => {
  if (!busy) {
    // What it says is about another import from now on.
    showMessage(result, "ok", "");
    openButton.hidden = true;
    showButtons();
  }
});
form.addEventListener("submit", (event) => {
  event.preventDefault();
  wait(opened?.language === "mongodb" ? "Writing the documents…" : "Writing the SQL…");
  vscode.postMessage({ type: "review", ...settings() });
});
openButton.addEventListener("click", () => {
  vscode.postMessage({ type: "openTable" });
});
find(".back").addEventListener("click", () => {
  dialog.close();
});
find(".run").addEventListener("click", () => {
  dialog.close();
  wait("Importing…");
  vscode.postMessage({ type: "import" });
});

window.addEventListener("message", ({ data }: MessageEvent<ToImport>) => {
  if (data.type === "open") {
    opened = data;
    const isMongodb = data.language === "mongodb";
    if (isMongodb) {
      find(".name span").textContent = "Name of the collection";
      reviewButton.textContent = "Review Documents";
      openButton.textContent = "Open Collection";
    }
    const made = isMongodb ? "a new collection" : "a new table";
    const into = data.create ? made : data.into;
    find("h1").textContent = `Import into ${into}`;
    const where = data.create && data.into !== "" ? `${data.connection} › ${data.into}` : "";
    find(".where span").textContent = where === "" ? data.connection : where;
    find(".name").hidden = !data.create;
    nameInput.disabled = !data.create;
    wait("Reading…");
    return;
  }
  busy = false;
  showMessage(result, "ok", "");
  switch (data.type) {
    case "source":
      showSource(data);
      break;
    case "review":
      find(".sql").textContent = data.sql;
      showMessage(
        note,
        data.allOrNothing ? "ok" : "warning",
        data.allOrNothing
          ? "All or nothing: if one row is refused, none is written."
          : "Nothing can be undone here: if one row is refused, those before it stay.",
      );
      dialog.showModal();
      break;
    case "done":
      showMessage(result, data.done ? "ok" : "error", data.message);
      openButton.hidden = !data.done;
      break;
    case "refused":
      showMessage(result, "error", data.message);
      break;
  }
  showButtons();
});
vscode.postMessage({ type: "ready" });
