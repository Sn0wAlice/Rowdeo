import type { DesignColumn, FromDesign, PartKind, ToDesign } from "../src/messages.ts";
import {
  addable,
  draftOf,
  type Form,
  type FormColumn,
  type FormPart,
  formOf,
  isChanged,
  isSame,
  kindName,
  nameOf,
  promise,
  type Ref,
  withColumn,
  withDraft,
  withFix,
  withPart,
} from "./designing.ts";
import { find, icon, showMessage } from "./ui.ts";

declare function acquireVsCodeApi(): { postMessage(message: FromDesign): void };
const vscode = acquireVsCodeApi();

document.body.innerHTML = `
<form>
  <header>
    <h1></h1>
    <p class="where"><span></span> ${icon("unlock")} read-write</p>
  </header>
  <section class="named" hidden>
    <label class="name"><span>Name of the table</span> <input required spellcheck="false"></label>
  </section>
  <section class="columns" hidden>
    <h2>Columns</h2>
    <div class="scroller"><table><thead><tr></tr></thead><tbody></tbody></table></div>
    <div class="adds"><button type="button" class="quiet">${icon("add")} Column</button></div>
  </section>
  <section class="parts" hidden>
    <h2></h2>
    <div class="list"></div>
    <div class="adds"></div>
  </section>
  <div class="buttons">
    <button type="submit" class="review" disabled>Review Changes</button>
    <button type="button" class="reload secondary" disabled>Discard Changes</button>
    <button type="button" class="open secondary" hidden>Open Table</button>
  </div>
  <div class="result" role="status" hidden></div>
  <datalist id="types"></datalist>
  <datalist id="methods"></datalist>
</form>
<dialog aria-labelledby="review-title" tabindex="-1">
  <h2 id="review-title"></h2>
  <div class="sql" tabindex="0"></div>
  <div class="notes" tabindex="0"></div>
  <div class="buttons">
    <button class="back secondary">Back</button>
    <button class="run"></button>
  </div>
</dialog>`;

type Opened = Extract<ToDesign, { type: "open" }>;

const formElement = find<HTMLFormElement>("form");
const dialog = find<HTMLDialogElement>("dialog");
const result = find(".result");
const reviewButton = find<HTMLButtonElement>(".review");
const reloadButton = find<HTMLButtonElement>(".reload");
const openButton = find<HTMLButtonElement>(".open");
const runButton = find<HTMLButtonElement>(".run");
const nameInput = find<HTMLInputElement>(".name input");
const addColumn = find<HTMLButtonElement>(".columns .adds button");

let opened: Opened | undefined;
let form: Form = { path: [], columns: [], parts: [], next: 0 };
/** The columns of the tables that foreign keys refer to, once they are read. */
const known = new Map<string, string[]>();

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

/** `key` finds it again once the page is drawn anew, so that the keyboard stays there. */
function button(
  name: Parameters<typeof icon>[0],
  label: string,
  key: string,
  click: () => void,
): HTMLButtonElement {
  const made = element("button", "", "quiet square");
  made.type = "button";
  made.title = made.ariaLabel = label;
  made.dataset.key = key;
  made.innerHTML = icon(name);
  made.addEventListener("click", click);
  return made;
}

function field(
  value: string,
  label: string,
  change: (value: string) => void,
  className = "",
): HTMLInputElement {
  const input = element("input", "", className);
  input.value = value;
  input.ariaLabel = label;
  input.spellcheck = false;
  input.addEventListener("input", () => {
    change(input.value);
    touched();
  });
  return input;
}

function check(
  checked: boolean,
  label: string,
  text: string,
  change: (checked: boolean) => void,
): HTMLLabelElement {
  const box = element("label", "", "check");
  const input = element("input");
  input.type = "checkbox";
  input.checked = checked;
  input.ariaLabel = label;
  input.addEventListener("change", () => {
    change(input.checked);
    touched();
  });
  box.append(input, text);
  return box;
}

function choice(
  options: { value: string; text: string }[],
  value: string,
  label: string,
  key: string,
  change: (value: string) => void,
): HTMLElement {
  const box = element("span", "", "select");
  const select = element("select");
  select.ariaLabel = label;
  select.dataset.key = key;
  select.append(...options.map(({ value, text }) => new Option(text, value)));
  select.value = value;
  select.addEventListener("change", () => {
    change(select.value);
    touched();
  });
  box.append(select);
  box.insertAdjacentHTML("beforeend", icon("chevron"));
  return box;
}

/** What the page said was about another state of the form. */
function touched(): void {
  showMessage(result, "ok", "");
  openButton.hidden = true;
  showButtons();
}

function showButtons(): void {
  const changed = opened !== undefined && (opened.create || isChanged(form, opened.design));
  reviewButton.disabled = !changed;
  reloadButton.hidden = opened?.create ?? true;
  reloadButton.disabled = !changed;
}

/** Draws again, and keeps the keyboard where it was, or puts it on `key`. */
function draw(key?: string): void {
  const wanted = key ?? (document.activeElement as HTMLElement | null)?.dataset.key;
  drawColumns();
  drawParts();
  if (wanted !== undefined) {
    document.querySelector<HTMLElement>(`[data-key="${wanted}"]`)?.focus();
  }
}

function changeForm(next: Form, key?: string): void {
  form = next;
  draw(key);
  touched();
}

function columnRow({ key, was, field: own }: FormColumn): HTMLElement {
  const editor = opened?.editor;
  const row = element("tr");
  const add = (...children: (Node | string)[]): HTMLElement => {
    const cell = element("td");
    cell.append(...children);
    row.append(cell);
    return cell;
  };
  const called = own.name || "the new column";
  const set = (change: Partial<DesignColumn>): void => {
    Object.assign(own, change);
  };
  const name = field(own.name, "Name of the column", (name) => {
    set({ name });
  });
  name.required = true;
  name.dataset.key = `name-${String(key)}`;
  // The keys and the indexes show it too.
  name.addEventListener("change", drawParts);
  add(name);

  const isComputed = own.computed !== null;
  const type = field(
    own.typeName,
    `Type of ${called}`,
    (typeName) => {
      set({ typeName });
    },
    "code",
  );
  type.setAttribute("list", "types");
  type.disabled = isComputed;
  const cell = add(type);
  const more = own.computed ?? own.other;
  if (more !== null) {
    cell.append(element("div", more, "more code muted"));
  }
  if (editor?.nullable) {
    const box = check(own.nullable, `${called} accepts NULL`, "", (nullable) => {
      set({ nullable });
    });
    box.querySelectorAll("input").forEach((input) => (input.disabled = isComputed));
    add(box);
  }
  const value = field(
    own.default ?? "",
    `Default value of ${called}`,
    (text) => {
      set({ default: text.trim() === "" ? null : text });
    },
    "code",
  );
  value.disabled = isComputed || own.automatic;
  add(value);
  if (editor?.automatic) {
    const box = check(own.automatic, `The server numbers ${called}`, "", (automatic) => {
      set({ automatic, ...(automatic ? { default: null } : {}) });
      value.disabled = automatic;
      value.value = own.default ?? "";
    });
    const isLocked = isComputed || (was !== null && !editor.automaticLater);
    box.querySelectorAll("input").forEach((input) => (input.disabled = isLocked));
    add(box);
  }
  add(
    button("trash", `Drop ${called}`, `drop-${String(key)}`, () => {
      const at = form.columns.findIndex((column) => column.key === key);
      const columns = form.columns.filter((column) => column.key !== key);
      const next = columns[at] ?? columns.at(-1);
      changeForm({ ...form, columns }, next ? `drop-${String(next.key)}` : "add-column");
    }),
  );
  return row;
}

function drawColumns(): void {
  const editor = opened?.editor;
  const heads = [
    "Name",
    "Type",
    ...(editor?.nullable ? ["NULL"] : []),
    "Default",
    ...(editor?.automatic ? ["Numbered"] : []),
    "",
  ];
  find(".columns thead tr").replaceChildren(
    ...heads.map((name) => {
      const head = element(name === "" ? "td" : "th", name);
      if (head instanceof HTMLTableCellElement && name !== "") {
        head.scope = "col";
      }
      return head;
    }),
  );
  find(".columns tbody").replaceChildren(...form.columns.map(columnRow));
  find(".columns table").hidden = form.columns.length === 0;
}

/** One column of a part, among those of a table. The fields of documents are typed. */
function columnChoice(
  ref: Ref,
  options: { value: string; text: string }[] | undefined,
  label: string,
  key: string,
  change: (ref: Ref) => void,
): HTMLElement {
  if (!options) {
    const input = field(nameOf(form, ref), label, change);
    input.placeholder = "Field";
    input.required = true;
    input.dataset.key = key;
    return input;
  }
  const value = String(ref);
  const isThere = options.some((option) => option.value === value);
  // It is gone, or not chosen yet: the review says so.
  const text = typeof ref === "string" && ref !== "" ? ref : "Choose…";
  return choice(isThere ? options : [{ value, text }, ...options], value, label, key, (next) => {
    // Its columns are known by their keys, those of the others by their names.
    change(options === ownColumns.last ? Number(next) : next);
  });
}

const ownColumns: { last: { value: string; text: string }[] } = { last: [] };

function partRow(own: FormPart): HTMLElement {
  const editor = opened?.editor;
  const { key, part } = own;
  const row = element("div", "", "part");
  const kind = editor ? kindName(part.kind, editor) : "";
  row.role = "group";
  row.ariaLabel = `${kind} ${part.name}`;
  row.append(element("span", kind));
  const canChange = opened?.create === true || editor?.alter.includes(part.kind) === true;
  if (part.fixed !== null || !canChange) {
    const names = own.columns.map(({ ref }) => nameOf(form, ref)).join(", ");
    const text = part.fixed ?? [part.name, part.expression || names].filter(Boolean).join(": ");
    row.append(element("div", text, "fixed code muted"));
  } else {
    row.append(partFields(own, kind));
  }
  if (canChange) {
    row.append(
      button("trash", `Drop this ${kind.toLowerCase()}`, `part-${String(key)}`, () => {
        const parts = form.parts.filter((other) => other !== own);
        changeForm({ ...form, parts }, "add-part");
      }),
    );
  }
  return row;
}

function partFields(own: FormPart, kind: string): HTMLElement {
  const editor = opened?.editor;
  const { key, part } = own;
  const id = String(key);
  const fields = element("div", "", "fields");
  // Neither has one in MongoDB, and the primary key of some databases loses it.
  if (editor?.columns || part.kind === "index") {
    const name = field(part.name, `Name of the ${kind.toLowerCase()}`, (name) => {
      part.name = name;
    });
    name.placeholder = "Name (optional)";
    name.dataset.key = `title-${id}`;
    fields.append(name);
  }
  if (part.kind === "check") {
    const text = element("textarea", "", "code");
    text.value = part.expression;
    text.rows = 1;
    text.required = true;
    text.spellcheck = false;
    text.ariaLabel = editor?.columns ? "Condition, in SQL" : "Filter that every document matches";
    text.placeholder = editor?.columns ? "price > 0" : "{ price: { $gt: 0 } }";
    text.dataset.key = `text-${id}`;
    text.addEventListener("input", () => {
      part.expression = text.value;
      touched();
    });
    fields.append(text);
    return fields;
  }
  const isForeign = part.kind === "foreign";
  const isIndex = part.kind === "index";
  const others =
    isSame(part.to, form.path) && part.to.length > 0
      ? ownColumns.last
      : known.get(part.to.join("\0"))?.map((name) => ({ value: name, text: name }));
  own.columns.forEach((column, at) => {
    const place = `${id}-${String(at)}`;
    const box = element("span", "", "column");
    const own_ = editor?.columns ? ownColumns.last : undefined;
    const label = `Column ${String(at + 1)} of the ${kind.toLowerCase()}`;
    box.append(
      columnChoice(column.ref, own_, label, `column-${place}`, (ref) => {
        column.ref = ref;
      }),
    );
    if (isForeign) {
      const label = `Column that column ${String(at + 1)} refers to`;
      box.append(
        element("span", "→"),
        columnChoice(own.others[at] ?? "", others ?? [], label, `other-${place}`, (ref) => {
          own.others[at] = ref;
        }),
      );
    }
    if (isIndex && editor?.descending) {
      const label = column.descending ? "Descending" : "Ascending";
      box.append(
        button(column.descending ? "down" : "up", label, `order-${place}`, () => {
          column.descending = !column.descending;
          changeForm(form);
        }),
      );
    }
    if (own.columns.length > 1) {
      box.append(
        button("close", "Remove this column", `less-${place}`, () => {
          own.columns.splice(at, 1);
          own.others.splice(at, 1);
          changeForm(form, `more-${id}`);
        }),
      );
    }
    fields.append(box);
  });
  fields.append(
    button("add", "Add a column", `more-${id}`, () => {
      own.columns.push({ ref: "", descending: false });
      if (isForeign) {
        own.others.push("");
      }
      changeForm(form, `column-${id}-${String(own.columns.length - 1)}`);
    }),
  );
  if (isForeign) {
    fields.append(element("span", "", "break"), element("span", "Refers to"));
    const target = element("button", part.to.join(" › ") || "Choose a Table…", "secondary");
    target.type = "button";
    target.dataset.key = `to-${id}`;
    target.addEventListener("click", () => {
      vscode.postMessage({ type: "pick", part: key });
    });
    fields.append(target);
    const rules = editor?.rules ?? [];
    for (const [event, rule] of [
      ["deleted", "onDelete"],
      ["updated", "onUpdate"],
    ] as const) {
      if (rules.length > 0) {
        const all = ["", ...rules].map((value) => ({ value, text: value || "NO ACTION" }));
        const label = `When its row is ${event}`;
        const box = choice(all, part[rule], label, `${rule}-${id}`, (value) => {
          part[rule] = value;
        });
        fields.append(element("span", event === "deleted" ? "ON DELETE" : "ON UPDATE"), box);
      }
    }
  }
  if (isIndex && editor?.uniqueIndex) {
    fields.append(
      check(part.unique, "Unique", "Unique", (unique) => {
        part.unique = unique;
      }),
    );
  }
  if (isIndex && (editor?.methods.length ?? 0) > 0) {
    const method = field(
      part.method,
      "Kind of index",
      (method) => {
        part.method = method;
      },
      "method code",
    );
    method.setAttribute("list", "methods");
    fields.append(method);
  }
  return fields;
}

function drawParts(): void {
  if (!opened) {
    return;
  }
  const { editor, create } = opened;
  ownColumns.last = form.columns.map(({ key, field }) => ({
    value: String(key),
    text: field.name || "(no name)",
  }));
  find(".parts .list").replaceChildren(...form.parts.map(partRow));
  const kinds = addable(form, editor, create);
  find(".parts .adds").replaceChildren(
    ...kinds.map((kind: PartKind, at) => {
      const add = element("button", "", "quiet");
      add.type = "button";
      add.innerHTML = icon("add");
      add.append(kindName(kind, editor));
      add.dataset.key = at === 0 ? "add-part" : `add-${kind}`;
      add.addEventListener("click", () => {
        const id = String(form.next);
        const isNamed = editor.columns || kind === "index";
        changeForm(withPart(form, kind, editor), `${isNamed ? "title" : "text"}-${id}`);
      });
      return add;
    }),
  );
}

function wait(text: string): void {
  formElement.inert = true;
  openButton.hidden = true;
  showMessage(result, "busy", text);
}

function askColumns(path: string[]): void {
  if (path.length > 0 && !isSame(path, form.path) && !known.has(path.join("\0"))) {
    vscode.postMessage({ type: "columns", path });
  }
}

function show(data: Opened): void {
  opened = data;
  const { editor, create, path, design, language } = data;
  const isMongodb = language === "mongodb";
  form = formOf(design, path);
  known.clear();
  const what = isMongodb ? "collection" : "table";
  const name = path.at(-1) ?? "";
  find("h1").textContent = create ? `New ${what}` : `Structure of ${name}`;
  const place = [data.connection, ...(create ? path : path.slice(0, -1))];
  find(".where span").textContent = place.join(" › ");
  find(".named").hidden = !create;
  nameInput.disabled = !create;
  find(".name span").textContent = `Name of the ${what}`;
  openButton.textContent = isMongodb ? "Open Collection" : "Open Table";
  find(".columns").hidden = !editor.columns;
  find(".parts").hidden = false;
  find(".parts h2").textContent = isMongodb ? "Validation and indexes" : "Keys, checks and indexes";
  const options = (values: string[]): Option[] => values.map((value) => new Option(value, value));
  find("#types").replaceChildren(...options(editor.types));
  find("#methods").replaceChildren(...options(editor.methods));
  if (create && editor.columns) {
    form = withColumn(form, editor);
  }
  draw();
  for (const { part } of form.parts) {
    askColumns(part.to);
  }
  if (create) {
    nameInput.focus();
  }
}
type Option = HTMLOptionElement;

function showReview(review: Extract<ToDesign, { type: "review" }>): void {
  if (!opened) {
    return;
  }
  const { create, language, connection, path } = opened;
  const name = create ? nameInput.value : (path.at(-1) ?? "");
  const verb = create ? "Create" : "Change";
  find("#review-title").textContent = `${verb} “${name}” on ${connection}?`;
  runButton.textContent = create ? "Create" : "Apply Changes";
  const end = language === "mongodb" ? "" : ";";
  find(".sql").textContent = review.statements.map((sql) => `${sql}${end}`).join("\n");
  const line = (kind: "warning" | "ok", text: string): HTMLElement => {
    const box = element("div");
    showMessage(box, kind, text);
    return box;
  };
  const lost = review.lost.length > 0 ? ["This cannot be undone.", ...review.lost].join("\n") : "";
  const { allOrNothing, statements, notes } = review;
  find(".notes").replaceChildren(
    ...(lost ? [line("warning", lost)] : []),
    line(allOrNothing ? "ok" : "warning", promise(statements.length, allOrNothing)),
    ...notes.map((note) => element("div", note, "muted")),
  );
  dialog.showModal();
}

nameInput.addEventListener("input", touched);
addColumn.dataset.key = "add-column";
addColumn.addEventListener("click", () => {
  if (opened) {
    changeForm(withColumn(form, opened.editor), `name-${String(form.next)}`);
  }
});
function review(): void {
  if (opened) {
    wait("Writing the statements…");
    const draft = draftOf(form, opened.design);
    vscode.postMessage({ type: "review", name: nameInput.value, draft });
  }
}
formElement.addEventListener("submit", (event) => {
  event.preventDefault();
  review();
});
reloadButton.addEventListener("click", () => {
  wait("Reading…");
  vscode.postMessage({ type: "reload" });
});
openButton.addEventListener("click", () => {
  vscode.postMessage({ type: "openTable" });
});
find(".back").addEventListener("click", () => {
  dialog.close();
});
runButton.addEventListener("click", () => {
  dialog.close();
  wait(opened?.create ? "Creating…" : "Changing…");
  vscode.postMessage({ type: "apply" });
});

window.addEventListener("message", ({ data }: MessageEvent<ToDesign>) => {
  switch (data.type) {
    case "picked": {
      const own = form.parts.find(({ key }) => key === data.part);
      if (own) {
        own.part.to = data.path;
        own.others = own.others.map(() => "");
        askColumns(data.path);
        changeForm(form, `other-${String(own.key)}-0`);
      }
      return;
    }
    case "columns":
      known.set(data.path.join("\0"), data.names);
      drawParts();
      return;
    case "open":
    case "review":
    case "refused":
      break;
  }
  formElement.inert = false;
  showMessage(result, "ok", "");
  if (data.type === "open") {
    show(data);
    if (data.message) {
      showMessage(result, data.message.failed ? "error" : "ok", data.message.text);
      openButton.hidden = data.message.failed;
    }
    if (data.start) {
      const { start } = data;
      if (start.type === "draft") {
        nameInput.value = start.name;
        for (const { to } of start.draft.parts) {
          askColumns(to);
        }
      }
      const changed =
        start.type === "draft" ? withDraft(form, start.draft) : withFix(form, start, data.editor);
      if (changed) {
        changeForm(changed);
        review();
        return;
      }
      showMessage(result, "error", `“${start.name}” is not an index of this table any more.`);
    }
  } else if (data.type === "review") {
    showReview(data);
  } else {
    showMessage(result, "error", data.message);
  }
  showButtons();
});
wait("Reading…");
vscode.postMessage({ type: "ready" });
