import type {
  ColumnPair,
  ComparedSide,
  Difference,
  DifferenceCounts,
  DifferenceKind,
  FromCompare,
  SideName,
  ToCompare,
} from "../src/messages.ts";
import { changesTo, firstKind, pairColumns, summary } from "./differences.ts";
import { find, icon, showFacts, showMessage } from "./ui.ts";

declare function acquireVsCodeApi(): { postMessage(message: FromCompare): void };
const vscode = acquireVsCodeApi();

const KINDS = { changed: "Changed", onlyLeft: "Only on the left", onlyRight: "Only on the right" };

document.body.innerHTML = `
<form>
  <header>
    <h1>Compare</h1>
    <dl hidden>
      <dt>Left</dt><dd class="left"></dd>
      <dt>Right</dt><dd class="right"></dd>
    </dl>
  </header>
  <section class="columns" hidden>
    <h2>Columns</h2>
    <table>
      <thead><tr>
        <th scope="col">Left</th><th scope="col">Right</th>
        <th scope="col" title="Rows with the same key are the same row">Key</th>
      </tr></thead>
      <tbody></tbody>
    </table>
    <p class="hint muted"></p>
  </section>
  <div class="buttons" hidden>
    <button type="submit" class="compare" disabled>Compare</button>
    <button type="button" class="stop secondary" hidden>Cancel</button>
  </div>
  <div class="result"><div role="status" hidden></div></div>
</form>
<main hidden>
  <p class="facts" role="status"></p>
  <section class="sync" hidden>
    <label class="direction">Make
      <span class="select"><select></select>${icon("chevron")}</span>
    </label>
    <label class="check"><input type="checkbox" name="insert"> <span></span></label>
    <label class="check"><input type="checkbox" name="update"> <span></span></label>
    <label class="check"><input type="checkbox" name="delete"> <span></span></label>
    <button class="review">Review SQL</button>
    <p class="muted"></p>
  </section>
  <section class="differences" hidden>
    <div class="kinds" role="group" aria-label="Which differences to show">
      <button class="quiet" data-kind="changed"></button>
      <button class="quiet" data-kind="onlyLeft"></button>
      <button class="quiet" data-kind="onlyRight"></button>
    </div>
    <p class="legend muted">In a cell that changed, the left is above the right.</p>
    <div class="scroller" tabindex="0"><table><thead><tr></tr></thead><tbody></tbody></table></div>
    <button class="more secondary" hidden>Show More</button>
  </section>
</main>
<dialog aria-labelledby="review-title" tabindex="-1">
  <h2 id="review-title">Review the changes</h2>
  <div class="sql" tabindex="0"></div>
  <div class="note"><div></div></div>
  <div class="buttons">
    <button class="back secondary">Back</button>
    <button class="script secondary">Open as SQL File</button>
    <button class="run">Write Changes</button>
  </div>
</dialog>`;

const dialog = find<HTMLDialogElement>("dialog");
const result = find(".result > div");
const note = find(".note > div");
const compareButton = find<HTMLButtonElement>(".compare");
const reviewButton = find<HTMLButtonElement>(".review");
const direction = find<HTMLSelectElement>(".direction select");
const more = find<HTMLButtonElement>(".more");
const actions = (["insert", "update", "delete"] as const).map((action) => ({
  action,
  check: find<HTMLInputElement>(`[name="${action}"]`),
}));

let sides: Record<SideName, ComparedSide> | undefined;
/** Reads what the user chose for each column of the left. */
let choices: (() => ColumnPair | undefined)[] = [];
/** Those of the differences on screen. */
let pairs: ColumnPair[] = [];
let counts: DifferenceCounts | undefined;
let kind: DifferenceKind = "changed";
let shown = 0;
let busy: "" | "opening" | "comparing" | "writing" = "opening";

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

function describe(box: HTMLElement, { name, connection, readOnly }: ComparedSide): void {
  box.textContent = "";
  box.append(name, element("span", ` · ${connection}`, "muted"));
  if (!readOnly) {
    box.insertAdjacentHTML(
      "beforeend",
      ` <span class="writes">${icon("unlock")} read-write</span>`,
    );
  }
}

function showColumns({ left, right }: Record<SideName, ComparedSide>): void {
  const matches = new Map(pairColumns(left, right).map((pair) => [pair.left, pair]));
  choices = [];
  const rows = left.columns.map(({ name, typeName }, index) => {
    const row = element("tr");
    const title = element("td", name);
    title.append(" ", element("span", typeName, "muted"));
    const box = element("span", "", "select");
    const select = element("select");
    select.ariaLabel = `What ${name} is compared with`;
    select.append(
      new Option("Not compared", "-1"),
      ...right.columns.map(
        ({ name, typeName }, at) => new Option(`${name} ${typeName}`, String(at)),
      ),
    );
    select.value = String(matches.get(index)?.right ?? -1);
    box.append(select);
    box.insertAdjacentHTML("beforeend", icon("chevron"));
    const key = element("input");
    key.type = "checkbox";
    key.checked = matches.get(index)?.key ?? false;
    key.ariaLabel = `${name} is in the key`;
    const update = (): void => {
      key.disabled = select.value === "-1";
    };
    select.addEventListener("change", update);
    update();
    const cells = [box, key].map((part) => {
      const cell = element("td");
      cell.append(part);
      return cell;
    });
    row.append(title, ...cells);
    choices.push(() => {
      const right = Number(select.value);
      return right < 0 ? undefined : { left: index, right, key: key.checked };
    });
    return row;
  });
  find(".columns tbody").replaceChildren(...rows);
  find(".columns").hidden = false;
}

const chosen = (): ColumnPair[] =>
  choices.map((read) => read()).filter((pair) => pair !== undefined);

/** Where the changes would go. */
const to = (): SideName => (direction.value === "left" ? "left" : "right");

function show(): void {
  const now = chosen();
  find(".hint").textContent = now.some(({ key }) => key)
    ? ""
    : "Without a key, whole rows are compared: one that changed counts once on each side.";
  compareButton.disabled = busy !== "" || now.length === 0;
  find(".columns").inert = busy !== "";
  find(".stop").hidden = busy !== "comparing";

  find("main").hidden = !counts;
  const canSync = showSync();
  // The next step is the filled one.
  compareButton.classList.toggle("secondary", canSync);
}

function showSync(): boolean {
  const section = find(".sync");
  const none = !counts || !firstKind(counts);
  section.hidden = none || direction.options.length === 0;
  if (!counts || !sides || section.hidden) {
    return false;
  }
  const side = sides[to()];
  const changes = changesTo(to(), counts);
  const words = { insert: "Add", update: "Update", delete: "Delete" };
  const wanted = actions.filter(({ action, check }) => {
    const count = changes[action];
    const possible = action === "insert" || side.key.length > 0;
    const label = check.parentElement;
    if (label) {
      label.hidden = count === 0;
      label.lastElementChild?.replaceChildren(
        `${words[action]} ${count.toLocaleString("en-US")} row${count === 1 ? "" : "s"}`,
      );
    }
    check.disabled = !possible;
    return check.checked && possible && count > 0;
  });
  find(".sync p").textContent =
    side.key.length > 0 ? "" : `${side.name} has no primary key: rows can only be added to it.`;
  reviewButton.disabled = busy !== "" || wanted.length === 0;
  section.inert = busy !== "";
  return true;
}

function showKinds(): void {
  for (const button of document.querySelectorAll<HTMLButtonElement>("[data-kind]")) {
    const own = button.dataset.kind as DifferenceKind;
    const count = counts?.[own] ?? 0;
    button.textContent = `${KINDS[own]} ${count.toLocaleString("en-US")}`;
    button.disabled = count === 0;
    button.ariaPressed = String(own === kind);
  }
  find(".legend").hidden = kind !== "changed";
}

function choose(next: DifferenceKind): void {
  kind = next;
  shown = 0;
  showKinds();
  const heads = pairs.map((pair) => {
    const left = sides?.left.columns[pair.left]?.name ?? "";
    const right = sides?.right.columns[pair.right]?.name ?? "";
    const names = { changed: left === right ? left : `${left} / ${right}` };
    const head = element("th", { ...names, onlyLeft: left, onlyRight: right }[kind]);
    head.scope = "col";
    return head;
  });
  find(".differences thead tr").replaceChildren(...heads);
  find(".differences tbody").replaceChildren();
  more.hidden = true;
  vscode.postMessage({ type: "differences", kind, offset: 0 });
}

function value(text: string | null | undefined, className: string): HTMLElement {
  const made = element("span", text ?? "NULL", className);
  made.classList.toggle("null", text === null || text === undefined);
  return made;
}

function line({ left, right, changed }: Difference): HTMLElement {
  const row = element("tr");
  pairs.forEach((_, index) => {
    const cell = element("td");
    if (changed.includes(index)) {
      cell.className = "changed";
      const parts = [value(left?.[index], "old"), value(right?.[index], "new")];
      parts.forEach((part, at) => {
        part.title = at === 0 ? "Left" : "Right";
      });
      cell.append(...parts);
    } else {
      cell.append(value((left ?? right)?.[index], ""));
    }
    row.append(cell);
  });
  return row;
}

function forget(): void {
  counts = undefined;
}

find("form").addEventListener("input", () => {
  if (busy === "") {
    // What was found is about other columns.
    forget();
    showMessage(result, "ok", "");
    show();
  }
});
find("form").addEventListener("submit", (event) => {
  event.preventDefault();
  forget();
  pairs = chosen();
  busy = "comparing";
  showMessage(result, "busy", "Reading both sides…");
  show();
  vscode.postMessage({ type: "compare", pairs });
});
find(".stop").addEventListener("click", () => {
  vscode.postMessage({ type: "cancel" });
});
for (const button of document.querySelectorAll<HTMLButtonElement>("[data-kind]")) {
  button.addEventListener("click", () => {
    choose(button.dataset.kind as DifferenceKind);
  });
}
more.addEventListener("click", () => {
  more.disabled = true;
  vscode.postMessage({ type: "differences", kind, offset: shown });
});
find(".sync").addEventListener("change", show);
reviewButton.addEventListener("click", () => {
  busy = "writing";
  showMessage(result, "busy", "Writing the SQL…");
  show();
  const [insert, update, remove] = actions.map(({ check }) => check.checked && !check.disabled);
  vscode.postMessage({
    type: "review",
    to: to(),
    insert: insert === true,
    update: update === true,
    delete: remove === true,
  });
});
find(".back").addEventListener("click", () => {
  dialog.close();
});
find(".script").addEventListener("click", () => {
  dialog.close();
  vscode.postMessage({ type: "script" });
});
find(".run").addEventListener("click", () => {
  dialog.close();
  busy = "writing";
  showMessage(result, "busy", "Writing the changes…");
  show();
  vscode.postMessage({ type: "write" });
});

function showReview(review: Extract<ToCompare, { type: "review" }>): void {
  const { sql, write, allOrNothing, computed, remaining } = review;
  const nothing = sql === "";
  find(".sql").textContent = nothing ? "-- There is nothing to write.\n" : sql;
  find(".run").hidden = !write || nothing;
  find(".script").hidden = nothing;
  // The only thing to do with it.
  find(".script").classList.toggle("secondary", write);
  const facts = [];
  if (!write) {
    facts.push("This connection is read-only: open the SQL to run it elsewhere.");
  } else if (allOrNothing) {
    facts.push("All or nothing: if one change is refused, none is written.");
  } else {
    facts.push("Nothing can be undone here: if one change is refused, those before it stay.");
  }
  if (remaining > 0) {
    facts.push(
      `These are the first changes. ${remaining.toLocaleString("en-US")} more are for the next time: compare again after this.`,
    );
  }
  if (computed > 0) {
    facts.push(
      `Left out, because the server computes what differs in them: ${computed.toLocaleString("en-US")}.`,
    );
  }
  showMessage(note, write && allOrNothing ? "ok" : "warning", facts.join("\n"));
  dialog.showModal();
}

window.addEventListener("message", ({ data }: MessageEvent<ToCompare>) => {
  switch (data.type) {
    case "open": {
      sides = { left: data.left, right: data.right };
      describe(find("dd.left"), data.left);
      describe(find("dd.right"), data.right);
      find("dl").hidden = false;
      find("form .buttons").hidden = false;
      showColumns(sides);
      const directions = { right: "the right like the left", left: "the left like the right" };
      direction.replaceChildren(
        ...(["right", "left"] as const)
          .filter((side) => sides?.[side].sync)
          .map((side) => new Option(directions[side], side)),
      );
      break;
    }
    case "progress":
      if (busy === "comparing") {
        const left = data.left.toLocaleString("en-US");
        const right = data.right.toLocaleString("en-US");
        showMessage(result, "busy", `Rows read: ${left} on the left, ${right} on the right`);
      }
      return;
    case "found": {
      const { onlyLeft, onlyRight, changed, same } = data;
      counts = { onlyLeft, onlyRight, changed, same };
      const [first = "", ...others] = summary(counts);
      showFacts(find(".facts"), first, ...others);
      for (const { action, check } of actions) {
        // Rows only go when the user says so.
        check.checked = action !== "delete";
      }
      const found = firstKind(counts);
      find(".differences").hidden = !found;
      if (found) {
        choose(found);
      }
      break;
    }
    case "differences":
      if (data.kind === kind && counts) {
        find(".differences tbody").append(...data.rows.map(line));
        shown += data.rows.length;
        more.hidden = data.rows.length === 0 || shown >= counts[kind];
        more.disabled = false;
      }
      return;
    case "review":
      showReview(data);
      break;
    case "written":
      forget();
      break;
    case "cancelled":
    case "refused":
      break;
  }
  busy = "";
  if (data.type === "written") {
    showMessage(result, data.ok ? "ok" : "error", data.message);
  } else if (data.type === "refused") {
    showMessage(result, "error", data.message);
  } else {
    showMessage(result, "warning", data.type === "cancelled" ? "Comparison cancelled" : "");
  }
  show();
});
showMessage(result, "busy", "Reading the columns…");
vscode.postMessage({ type: "ready" });
