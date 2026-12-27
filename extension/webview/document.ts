import type { BlockState, FromDocument, ToDocument } from "../src/messages.ts";
import type { Value } from "./edits.ts";
import { createEmpty } from "./empty.ts";
import { drawMarkdown } from "./markdown.ts";
import { pictureOf } from "./picture.ts";
import { createChart } from "./plot.ts";
import { find, icon, showFacts, showMessage } from "./ui.ts";
import { plural } from "./viewer.ts";

declare function acquireVsCodeApi(): { postMessage(message: FromDocument): void };
const vscode = acquireVsCodeApi();
const post = (message: FromDocument): void => {
  vscode.postMessage(message);
};

document.body.innerHTML = `
<header>
  <div class="status" role="status"></div>
  <div class="actions">
    <button class="clear quiet" title="Forget the results of this document">${icon("trash")}Clear Results</button>
    <button class="stop secondary">Cancel All</button>
    <button class="all">${icon("play")}Run All</button>
  </div>
</header>
<div class="message" role="alert" hidden></div>
<main><article></article></main>`;
const status = find(".status");
const failed = find(".message");
const article = find("article");
const all = find<HTMLButtonElement>(".all");
const stop = find<HTMLButtonElement>(".stop");
const clear = find<HTMLButtonElement>(".clear");
const showEmpty = createEmpty(find("main"));

const time = new Intl.DateTimeFormat("en-US", { dateStyle: "medium", timeStyle: "short" });

interface Rows {
  columns: string[];
  rows: Value[][];
}
const received = new Map<string, Rows>();
/** Drawings stay while the text around them changes. */
let drawings = new Map<string, HTMLElement>();
/** Queries that the user opened or closed, by the place of their block. */
const opened = new Map<number, boolean>();
let blocks: BlockState[] = [];

function element(tag: string, className = "", text = ""): HTMLElement {
  const made = document.createElement(tag);
  made.className = className;
  made.textContent = text;
  return made;
}

function button(label: string, focus: string, run: () => void): HTMLButtonElement {
  const made = document.createElement("button");
  made.className = "secondary";
  made.textContent = label;
  made.dataset["focus"] = focus;
  made.addEventListener("click", run);
  return made;
}

function message(kind: "error" | "warning" | "busy", text: string): HTMLElement {
  const box = element("div");
  showMessage(box, kind, text);
  return box;
}

const canRun = ({ error, refusal, running }: BlockState): boolean =>
  error === null && refusal === null && running === null;

function drawBlock(index: number, kept: Map<string, HTMLElement>): HTMLElement {
  const block = blocks[index];
  const figure = element("figure");
  if (!block) {
    return figure;
  }
  const { key, title, connection, sql, answer, running, failure } = block;
  const name = title || (block.name ?? `Query ${String(index + 1)}`);
  figure.ariaLabel = name;

  const head = element("div", "head");
  head.append(element("strong", title ? "" : "untitled", name));
  if (block.name !== null && title) {
    // What the other blocks call it.
    head.append(element("span", "connection", block.name));
  }
  if (connection !== "") {
    head.append(element("span", "connection", connection));
  }
  if (block.writes) {
    const mode = element("span", "mode");
    mode.innerHTML = icon("unlock");
    mode.append("Read-write");
    mode.title = "This database cannot enforce read-only";
    head.append(mode);
  }
  if (running) {
    head.append(
      button("Cancel", `run ${String(index)}`, () => {
        post({ type: "cancel", keys: [key] });
      }),
    );
  } else {
    const run = button(answer ? "Run Again" : "Run", `run ${String(index)}`, () => {
      post({ type: "run", keys: [key] });
    });
    run.disabled = !canRun(block);
    run.setAttribute("aria-label", `${run.textContent}: ${name}`);
    head.append(run);
  }
  figure.append(head);

  if (block.error === null && block.links.length > 0) {
    figure.append(drawLinks(block));
  }

  const problem = block.error ?? block.refusal;
  if (problem !== null) {
    figure.append(message("error", problem));
  } else if (running) {
    figure.append(message("busy", running === "now" ? "Running…" : "Waiting for its turn"));
  } else if (failure) {
    figure.append(
      failure.quiet ? element("p", "quietly", failure.message) : message("error", failure.message),
    );
  }
  if (answer?.changed) {
    figure.append(
      message(
        "warning",
        block.links.length > 0
          ? "This query, or one that it takes values from, has changed since this result\nRun it again to bring the drawing up to date."
          : "The query has changed since this result\nRun it again to bring the drawing up to date.",
      ),
    );
  } else if (answer?.old) {
    figure.append(
      message(
        "warning",
        "This result is old: a block that gives it values has run since\nRun it again to bring the drawing up to date.",
      ),
    );
  }

  const rows = answer && received.get(answer.id);
  if (rows) {
    const { chart, x, y, order } = block;
    const of = JSON.stringify([index, answer.id, chart, x, y, order]);
    const drawing = drawings.get(of) ?? drawAnswer(block, rows, answer.complete);
    kept.set(of, drawing);
    const when = `${time.format(answer.at)} on ${answer.connection}`;
    figure.append(drawing, element("p", "when", when));
    if (answer.note !== undefined) {
      figure.append(element("p", "when links", answer.note));
    }
  }

  if (sql !== "") {
    const query = document.createElement("details");
    // Before the first run, the query is what there is to see.
    query.open = opened.get(index) ?? !answer;
    const summary = element("summary", "", "Query");
    summary.dataset["focus"] = `query ${String(index)}`;
    summary.addEventListener("click", () => {
      opened.set(index, !query.open);
    });
    query.append(summary, element("pre", "", sql));
    figure.append(query);
  }
  return figure;
}

/** Where the values come from, and what runs before: to be read before anything runs. */
function drawLinks({ connection, links, first }: BlockState): HTMLElement {
  const lines = links.map(({ parameter, from, column }) => {
    const source = blocks.find(({ name }) => name === from);
    const other = source && source.connection !== connection ? `, on ${source.connection}` : "";
    return `:${parameter} is ${column} of "${from}"${other}`;
  });
  const names = first.map((at) => `"${blocks[at]?.name ?? ""}"`);
  return element("p", "quietly links", `${lines.join("\n")}\nRuns ${names.join(", then ")} first`);
}

function drawAnswer(block: BlockState, { columns, rows }: Rows, complete: boolean): HTMLElement {
  const picture = pictureOf(block, columns, rows, complete);
  if (picture.type === "error") {
    return message("error", picture.text);
  }
  const box = element("div", `drawing ${picture.type}`);
  if (picture.type === "chart") {
    box.classList.add("plotter", picture.look);
    createChart(box).draw(picture.taken, picture.setup, picture.look);
  } else if (picture.type === "number") {
    box.append(
      element("div", "big", picture.text),
      element("div", "name", picture.name),
      element("p", "drawn", picture.covered),
    );
  } else {
    const table = document.createElement("table");
    const head = table.createTHead().insertRow();
    const body = table.createTBody();
    picture.names.forEach((name, i) => {
      head.append(element("th", picture.numbers[i] ? "right" : "", name));
    });
    for (const row of picture.rows) {
      const line = body.insertRow();
      row.forEach((value, i) => {
        const cell = element("td", picture.numbers[i] ? "right" : "", value ?? "NULL");
        cell.classList.toggle("null", value == null);
        line.append(cell);
      });
    }
    const wide = element("div", "wide");
    wide.tabIndex = 0;
    wide.append(table);
    box.append(element("p", "drawn", picture.covered), wide);
  }
  return box;
}

function show({ content, error, blocks: now }: ToDocument & { type: "document" }): void {
  blocks = now;
  const active = document.activeElement;
  const focus = active instanceof HTMLElement ? active.dataset["focus"] : undefined;
  // Before the drawings move to their new blocks, which takes the keyboard away.
  const inside = article.contains(active);
  const kept = new Map<string, HTMLElement>();
  const drawn = drawMarkdown(
    content,
    (index) => drawBlock(index, kept),
    (url) => {
      post({ type: "openLink", url });
    },
  );
  article.replaceChildren(...drawn);
  // The keyboard stays in the drawing, or on the button, that it was in.
  const back =
    focus === undefined ? active : article.querySelector<HTMLElement>(`[data-focus="${focus}"]`);
  if (inside && back instanceof HTMLElement) {
    back.focus({ preventScroll: true });
  }
  drawings = kept;
  const used = new Set(blocks.map(({ answer }) => answer?.id));
  for (const id of received.keys()) {
    if (!used.has(id)) {
      received.delete(id);
    }
  }

  showMessage(failed, "error", error ?? "");
  const written = content.some(({ type }) => type !== "space");
  article.hidden = !written;
  showEmpty(
    written || error !== null
      ? undefined
      : {
          scene: "logo",
          title: "An empty document",
          text: "Write Markdown in it, and code blocks of type rowdeo: they become charts.",
        },
  );

  const running = new Set(blocks.flatMap(({ key, running: state }) => (state ? [key] : []))).size;
  const never = blocks.filter(({ answer }) => !answer).length;
  const changed = blocks.filter(({ answer }) => answer?.changed).length;
  const old = blocks.filter(({ answer }) => answer?.old && !answer.changed).length;
  const facts = [
    ...(never > 0 ? [`${String(never)} without a result`] : []),
    ...(changed > 0 ? [`${String(changed)} changed since`] : []),
    ...(old > 0 ? [`${String(old)} old`] : []),
  ];
  if (running > 0) {
    showFacts(status, "Running…", `${String(running)} left`);
  } else {
    showFacts(status, plural(blocks.length, "block"), ...facts);
  }
  // The keyboard goes from one button to the one that takes its place.
  const swap = active === all || active === stop;
  all.hidden = blocks.length === 0 || running > 0;
  all.disabled = !blocks.some(canRun);
  stop.hidden = running === 0;
  clear.hidden = !blocks.some(({ answer }) => answer);
  if (swap) {
    (running > 0 ? stop : all).focus();
  }
}

all.addEventListener("click", () => {
  post({ type: "run", keys: blocks.filter(canRun).map(({ key }) => key) });
});
stop.addEventListener("click", () => {
  post({ type: "cancel", keys: blocks.filter(({ running }) => running).map(({ key }) => key) });
});
clear.addEventListener("click", () => {
  post({ type: "clear" });
});
window.addEventListener("message", ({ data }: MessageEvent<ToDocument>) => {
  if (data.type === "rows") {
    received.set(data.id, data);
  } else {
    show(data);
  }
});
post({ type: "ready" });
