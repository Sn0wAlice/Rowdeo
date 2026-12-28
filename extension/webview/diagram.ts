import type { Diagram, FromDiagram, ToDiagram } from "../src/messages.ts";
import {
  arrange,
  cardShapes,
  edgeShapes,
  legend,
  nameOf,
  shownLinks,
  startingDetail,
  wholeShapes,
  type Detail,
  type Picture,
  type Shape,
  type Tone,
  type View,
} from "./arranging.ts";
import { createEmpty } from "./empty.ts";
import { FONT, measure } from "./lettering.ts";
import { ABOVE, BELOW, pdf, type Paint } from "./pdf.ts";
import { find, icon, showFacts, showMessage } from "./ui.ts";

declare function acquireVsCodeApi(): { postMessage(message: FromDiagram): void };
const vscode = acquireVsCodeApi();

const CLOSEST = 2;
/** What a canvas can hold, on a side and in all. */
const MOST_PIXELS = { side: 16_000, area: 120_000_000 };

/** Those of the theme are in `diagram.css`. */
const THEME: Record<Tone, string> = {
  text: "var(--text)",
  muted: "var(--muted)",
  line: "var(--card-line)",
  card: "var(--card)",
  link: "var(--link)",
  guess: "var(--guess)",
};
/** A file is read on paper, or next to other ones: always on white. */
const PAPER: Record<Tone, string> = {
  text: "#1f1f1f",
  muted: "#5f5f5f",
  line: "#b8b8b8",
  card: "#ffffff",
  link: "#0b5cad",
  guess: "#767676",
};

document.body.innerHTML = `
<header>
  <div class="status" role="status"></div>
  <label class="field"><span class="what">Columns</span>
    <span class="select"><select class="detail">
      <option value="all">All</option>
      <option value="keys">Keys and links</option>
      <option value="names">None</option>
    </select>${icon("chevron")}</span>
  </label>
  <label class="check"><input type="checkbox" class="guesses" checked>Guessed links</label>
  <div class="zoom" role="group" aria-label="Zoom">
    <button type="button" class="quiet square" data-zoom="out" title="Zoom Out (−)" aria-label="Zoom Out">−</button>
    <span class="scale"></span>
    <button type="button" class="quiet square" data-zoom="in" title="Zoom In (+)" aria-label="Zoom In">+</button>
    <button type="button" class="quiet" data-zoom="fit" title="Show All (0)">Fit</button>
  </div>
  <button type="button" class="quiet square refresh" title="Refresh" aria-label="Refresh">${icon("refresh")}</button>
  <button type="button" class="secondary export">${icon("export")}Export…</button>
</header>
<aside aria-label="Tables">
  <input type="search" class="search" placeholder="Find a table or a column" aria-label="Find a table or a column" spellcheck="false">
  <div class="list" role="listbox" aria-label="Tables" tabindex="0"></div>
  <section class="details" aria-live="polite" hidden>
    <h2></h2>
    <div class="actions">
      <button type="button" class="secondary open">${icon("table")}Open Table</button>
      <button type="button" class="secondary around" aria-pressed="false">Only Its Links</button>
    </div>
    <ul class="links"></ul>
    <ul class="columns" aria-label="Columns"></ul>
  </section>
</aside>
<main>
  <div class="message" hidden></div>
  <div class="canvas" tabindex="0" role="group" aria-label="Diagram. Arrow keys move it, plus and minus zoom, 0 shows all. The list of tables says the same in words."></div>
  <div class="legend muted"></div>
</main>`;

const message = find(".message");
const canvas = find(".canvas");
const list = find(".list");
const search = find<HTMLInputElement>(".search");
const detail = find<HTMLSelectElement>(".detail");
const guesses = find<HTMLInputElement>(".guesses");
const around = find<HTMLButtonElement>(".around");

const empty = createEmpty(find("main"));

let shown: Extract<ToDiagram, { type: "diagram" }> | undefined;
let picture: Picture = { cards: [], edges: [], width: 0, height: 0 };
let view: View = { detail: "all", guesses: true, around: null };
let selected: number | undefined;
/** The size of the drawing, and where its corner is. */
let place = { scale: 1, x: 0, y: 0 };
/** Until the user moves the drawing, all of it stays in sight. */
let fitted = true;

const none: Diagram = { tables: [], links: [], sampled: false, unread: [] };
const diagram = (): Diagram => shown?.diagram ?? none;
const label = (at: number): string => {
  const table = diagram().tables[at];
  return table ? nameOf(table.path, table.outside) : "";
};
const round = (value: number): string => String(Math.round(value * 100) / 100);
const count = (number: number, what: string): string =>
  `${number.toLocaleString("en-US")} ${what}${number === 1 ? "" : "s"}`;

/** Names only ever go through `textContent`: they cannot become markup. */
function svg(tag: string, attributes: Record<string, string>, text = ""): SVGElement {
  const made = document.createElementNS("http://www.w3.org/2000/svg", tag);
  for (const [name, value] of Object.entries(attributes)) {
    made.setAttribute(name, value);
  }
  made.textContent = text;
  return made;
}

function element(tag: string, text = "", className = ""): HTMLElement {
  const made = document.createElement(tag);
  made.textContent = text;
  made.className = className;
  return made;
}

function draw(shape: Shape, colors: Record<Tone, string>): SVGElement {
  if (shape.type === "box") {
    const { x, y, width, height } = shape;
    const size = { x: round(x), y: round(y), width: round(width), height: round(height) };
    return svg("rect", { ...size, rx: "4", fill: colors.card, stroke: colors.line });
  }
  if (shape.type === "text") {
    const { x, y, text, size, bold, tone } = shape;
    const font = { "font-size": String(size), ...(bold && { "font-weight": "bold" }) };
    return svg("text", { x: round(x), y: round(y), fill: colors[tone], ...font }, text);
  }
  const points = shape.points.map(round);
  const at = (from: number, to: number): string => points.slice(from, to).join(" ");
  return shape.type === "curve"
    ? svg("path", {
        d: `M${at(0, 2)}C${at(2, 8)}`,
        fill: "none",
        stroke: colors[shape.tone],
        "stroke-width": "1.2",
        ...(shape.dashed && { "stroke-dasharray": "5 4" }),
      })
    : svg("path", { d: `M${at(0, 2)}L${at(2, 6)}Z`, fill: colors[shape.tone] });
}

const world = svg("g", {});
const surface = svg("svg", { "font-family": FONT, "aria-hidden": "true" });
surface.append(world);
canvas.append(surface);

function move(): void {
  const { scale, x, y } = place;
  world.setAttribute("transform", `translate(${round(x)} ${round(y)}) scale(${String(scale)})`);
  find(".scale").textContent = `${String(Math.round(scale * 100))}%`;
}

function fit(): void {
  const { clientWidth, clientHeight } = canvas;
  if (picture.width > 0 && clientWidth > 0 && clientHeight > 0) {
    const scale = Math.min(1, clientWidth / picture.width, clientHeight / picture.height);
    const middle = (room: number, size: number): number => (room - size * scale) / 2;
    place = {
      ...{ scale, x: middle(clientWidth, picture.width) },
      y: middle(clientHeight, picture.height),
    };
  }
  fitted = true;
  move();
}

/** The point at `x` and `y` of the page stays where it is. */
function zoom(by: number, x = canvas.clientWidth / 2, y = canvas.clientHeight / 2): void {
  const { width, height } = picture;
  const whole = Math.min(canvas.clientWidth / width, canvas.clientHeight / height, 1);
  const scale = Math.min(CLOSEST, Math.max(whole / 2, place.scale * by));
  const ratio = scale / place.scale;
  place = { scale, x: x - (x - place.x) * ratio, y: y - (y - place.y) * ratio };
  fitted = false;
  move();
}

function pan(x: number, y: number): void {
  // Some of the drawing always stays in sight.
  const keep = (at: number, size: number, room: number): number =>
    Math.min(room - 60, Math.max(60 - size * place.scale, at));
  place.x = keep(place.x + x, picture.width, canvas.clientWidth);
  place.y = keep(place.y + y, picture.height, canvas.clientHeight);
  fitted = false;
  move();
}

/** At a size that can be read. */
function show(at: number): void {
  const card = picture.cards.find((card) => card.at === at);
  if (card) {
    const scale = Math.max(place.scale, 0.8);
    place = {
      scale,
      x: canvas.clientWidth / 2 - (card.x + card.width / 2) * scale,
      y: canvas.clientHeight / 2 - (card.y + Math.min(card.height, 200) / 2) * scale,
    };
    fitted = false;
    move();
  }
}

function status(): void {
  const { tables, links, unread } = diagram();
  const declared = links.filter(({ guessed }) => !guessed).length;
  const own = tables.filter(({ outside }) => !outside).length;
  const what = shown?.language === "mongodb" ? "collection" : "table";
  showFacts(
    find(".status"),
    count(own, what),
    ...(declared > 0 ? [count(declared, "declared link")] : []),
    ...(links.length > declared ? [count(links.length - declared, "guessed link")] : []),
    ...(links.length === 0 ? ["no links"] : []),
    shown?.title ?? "",
    ...(shown && shown.connection !== shown.title ? [shown.connection] : []),
  );
  const said = legend("", diagram(), picture, { ...view, around: null }).slice(1);
  find(".legend").textContent = said.join(" ");
  if (unread.length > 0) {
    const names = unread.length > 5 ? `${unread.slice(0, 5).join(", ")}…` : unread.join(", ");
    showMessage(
      message,
      "warning",
      `The fields of ${count(unread.length, what)} could not be read: links may be missing.\n${names}`,
    );
  } else {
    showMessage(message, "ok", "");
  }
  canvas.hidden = tables.length === 0;
  const nothing = { scene: "tumbleweed", title: `No ${what}s` } as const;
  empty(tables.length === 0 ? nothing : undefined);
  guesses.disabled = !links.some(({ guessed }) => guessed);
  find<HTMLButtonElement>(".export").disabled = picture.cards.length === 0;
}

function mark(): void {
  for (const one of world.querySelectorAll(".selected")) {
    one.classList.remove("selected");
  }
  for (const one of world.querySelectorAll<SVGElement>("[data-at]")) {
    const places = one.dataset["at"]?.split(" ") ?? [];
    one.classList.toggle("selected", places.includes(String(selected)));
  }
}

function redraw(): void {
  picture = arrange(diagram(), view);
  world.replaceChildren(
    ...picture.edges.map((edge) => {
      const { from, to } = edge.link;
      const group = svg("g", { class: "edge", "data-at": `${String(from)} ${String(to)}` });
      group.append(...edgeShapes(edge).map((shape) => draw(shape, THEME)));
      return group;
    }),
    ...picture.cards.map((card) => {
      const group = svg("g", { class: "card", "data-at": String(card.at) });
      // The names whole, which the card may have cut.
      const names = card.rows.map(({ name, typeName }) => `\n${name} ${typeName}`).join("");
      group.append(svg("title", {}, `${card.title}${names}`));
      group.append(...cardShapes(card).map((shape) => draw(shape, THEME)));
      return group;
    }),
  );
  mark();
  status();
}

/** The tables that the list shows, in its order. */
let found: number[] = [];

function fillList(): void {
  const wanted = search.value.trim().toLowerCase();
  const { tables } = diagram();
  const matches = tables.flatMap(({ columns }, at) => {
    const inName = label(at).toLowerCase().includes(wanted);
    const column = inName
      ? undefined
      : columns.find(({ name }) => name.toLowerCase().includes(wanted))?.name;
    return inName || column !== undefined ? [{ at, column }] : [];
  });
  // The names first: a column is what one looks for when no table has the name.
  matches.sort((a, b) => Number(a.column !== undefined) - Number(b.column !== undefined));
  found = matches.map(({ at }) => at);
  list.replaceChildren(
    ...matches.map(({ at, column }) => {
      const option = element("div", label(at));
      option.role = "option";
      option.id = `t${String(at)}`;
      option.dataset["at"] = String(at);
      if (column !== undefined) {
        option.append(" ", element("span", column, "muted"));
      }
      return option;
    }),
    ...(matches.length === 0 && tables.length > 0
      ? [element("p", "Nothing has this name.", "muted")]
      : []),
  );
  markList();
}

function markList(): void {
  for (const option of list.querySelectorAll<HTMLElement>("[role=option]")) {
    const current = option.dataset["at"] === String(selected);
    option.ariaSelected = String(current);
    if (current) {
      option.scrollIntoView({ block: "nearest" });
    }
  }
  const current = selected !== undefined && found.includes(selected);
  list.setAttribute("aria-activedescendant", current ? `t${String(selected)}` : "");
}

function details(): void {
  const at = selected;
  const table = at === undefined ? undefined : diagram().tables[at];
  find(".details").hidden = !table;
  if (at === undefined || !table) {
    return;
  }
  find(".details h2").textContent = label(at);
  around.ariaPressed = String(view.around === at);
  const links = shownLinks(diagram(), { ...view, around: null });
  const words = links.flatMap(({ from, columns, to, others, guessed }) => {
    const line = (own: string[], mark: string, other: number, names: string[]): HTMLElement => {
      const item = document.createElement("li");
      const button = element("button", "", "quiet") as HTMLButtonElement;
      button.type = "button";
      button.dataset["go"] = String(other);
      button.innerHTML = icon(guessed ? "guess" : "references");
      const text = `${own.join(", ")} ${mark} ${label(other)}.${names.join(", ")}`;
      button.append(element("span", text));
      button.title = guessed ? `${text}\nNot declared, guessed from the names` : text;
      item.append(button);
      if (guessed) {
        item.append(element("span", "guessed", "muted"));
      }
      return item;
    };
    return [
      ...(from === at ? [line(columns, "→", to, others)] : []),
      ...(to === at ? [line(others, "←", from, columns)] : []),
    ];
  });
  find(".links").replaceChildren(
    ...(words.length > 0 ? words : [element("li", "No links", "muted")]),
  );
  find(".columns").replaceChildren(
    ...table.columns.map(({ name, typeName, key }) => {
      const item = document.createElement("li");
      item.append(element(key ? "strong" : "span", name), " ", element("span", typeName, "muted"));
      if (key) {
        item.append(element("span", " primary key", "muted"));
      }
      return item;
    }),
  );
}

function select(at: number | undefined, go: boolean): void {
  selected = at;
  if (view.around !== null && at !== undefined && !picture.cards.some((card) => card.at === at)) {
    view = { ...view, around: null };
    redraw();
    fit();
  }
  mark();
  markList();
  details();
  if (go && at !== undefined) {
    show(at);
  }
}

function change(next: Partial<View>): void {
  view = { ...view, ...next };
  redraw();
  details();
  fit();
}

/** The drawing as a file has it: with its legend, on white. */
function sheet(): { shapes: Shape[]; width: number; height: number } {
  return wholeShapes(picture, legend(shown?.title ?? "", diagram(), picture, view));
}

function image({ shapes, width, height }: ReturnType<typeof sheet>): SVGElement {
  const size = { width: String(width), height: String(height) };
  const made = svg("svg", {
    ...{ ...size, viewBox: `0 0 ${String(width)} ${String(height)}` },
    "font-family": FONT,
  });
  made.append(
    svg("rect", { ...size, fill: "#ffffff" }),
    ...shapes.map((shape) => draw(shape, PAPER)),
  );
  return made;
}

function canvasOf(width: number, height: number): [HTMLCanvasElement, CanvasRenderingContext2D] {
  const made = document.createElement("canvas");
  [made.width, made.height] = [Math.ceil(width), Math.ceil(height)];
  const context = made.getContext("2d");
  if (!context) {
    throw new Error("This picture cannot be drawn here.");
  }
  return [made, context];
}

/** The texts that a PDF cannot write, as black on nothing. */
function paint(text: string, size: number, bold: boolean): Paint {
  const sharp = 4;
  const [made, context] = canvasOf(
    measure(text, size, bold) * sharp,
    size * (ABOVE + BELOW) * sharp,
  );
  const { width, height } = made;
  context.font = `${bold ? "bold " : ""}${String(size * sharp)}px ${FONT}`;
  context.fillText(text, 0, size * ABOVE * sharp);
  const { data } = context.getImageData(0, 0, width, height);
  return {
    width,
    height,
    cover: Uint8Array.from({ length: width * height }, (_, i) => data[i * 4 + 3] ?? 0),
  };
}

async function png(): Promise<{ content: Uint8Array; reduced: number | null }> {
  const drawing = sheet();
  const { width, height } = drawing;
  const { side, area } = MOST_PIXELS;
  // Twice as sharp as a screen, when there is room for it.
  const scale = Math.min(2, side / width, side / height, Math.sqrt(area / (width * height)));
  const [made, context] = canvasOf(width * scale, height * scale);
  const text = new XMLSerializer().serializeToString(image(drawing));
  const picture = new Image();
  picture.src = `data:image/svg+xml;charset=utf-8,${encodeURIComponent(text)}`;
  await picture.decode();
  context.drawImage(picture, 0, 0, made.width, made.height);
  const blob = await new Promise<Blob | null>((resolve) => {
    made.toBlob(resolve, "image/png");
  });
  if (!blob) {
    throw new Error("This diagram is too big for an image. Export a PDF instead.");
  }
  return { content: new Uint8Array(await blob.arrayBuffer()), reduced: scale < 1 ? scale : null };
}

/** No script, no style and nothing remote: only the drawing. */
function page(): Uint8Array {
  const made = document.implementation.createHTMLDocument(shown?.title ?? "");
  const policy = made.createElement("meta");
  policy.httpEquiv = "Content-Security-Policy";
  policy.content = "default-src 'none'";
  const charset = made.createElement("meta");
  charset.setAttribute("charset", "utf-8");
  made.head.prepend(charset, policy);
  made.documentElement.lang = "en";
  made.body.append(image(sheet()));
  return new TextEncoder().encode(`<!DOCTYPE html>\n${made.documentElement.outerHTML}\n`);
}

async function send(format: Extract<ToDiagram, { type: "draw" }>["format"]): Promise<void> {
  try {
    const drawn =
      format === "png"
        ? await png()
        : {
            content: format === "pdf" ? pdf(shown?.title ?? "", sheet(), PAPER, paint) : page(),
            reduced: null,
          };
    vscode.postMessage({ type: "drawn", ...drawn });
  } catch (error) {
    const message = error instanceof Error ? error.message : String(error);
    vscode.postMessage({ type: "undrawn", message });
  }
}

window.addEventListener("message", ({ data }: MessageEvent<ToDiagram>) => {
  if (data.type === "reading") {
    showMessage(message, "busy", "Reading the tables…");
  } else if (data.type === "failed") {
    showMessage(message, "error", data.message);
  } else if (data.type === "draw") {
    void send(data.format);
  } else {
    // A table may have another place, or be gone.
    const again = (at: number | null | undefined): number | undefined => {
      const path = JSON.stringify(diagram().tables[at ?? -1]?.path);
      const index = data.diagram.tables.findIndex((table) => JSON.stringify(table.path) === path);
      return index < 0 ? undefined : index;
    };
    const first = shown === undefined;
    [selected, view] = [again(selected), { ...view, around: again(view.around) ?? null }];
    shown = data;
    if (first) {
      view.detail = startingDetail(data.diagram.tables.length);
      detail.value = view.detail;
    }
    if (data.language === "mongodb") {
      search.placeholder = "Find a collection or a field";
      search.ariaLabel = search.placeholder;
      find(".what").textContent = "Fields";
      find(".open").lastChild?.replaceWith("Open Collection");
    }
    redraw();
    fillList();
    details();
    if (first || fitted) {
      fit();
    }
  }
});

detail.addEventListener("change", () => {
  change({ detail: detail.value as Detail });
});
guesses.addEventListener("change", () => {
  change({ guesses: guesses.checked });
});
around.addEventListener("click", () => {
  change({ around: view.around === selected ? null : (selected ?? null) });
});
find(".open").addEventListener("click", () => {
  const path = selected === undefined ? undefined : diagram().tables[selected]?.path;
  if (path) {
    vscode.postMessage({ type: "openTable", path });
  }
});
find(".refresh").addEventListener("click", () => {
  vscode.postMessage({ type: "refresh" });
});
find(".export").addEventListener("click", () => {
  vscode.postMessage({ type: "export" });
});
find(".zoom").addEventListener("click", ({ target }) => {
  const how = target instanceof HTMLElement ? target.dataset["zoom"] : undefined;
  if (how === "fit") {
    fit();
  } else if (how !== undefined) {
    zoom(how === "in" ? 1.25 : 0.8);
  }
});

search.addEventListener("input", fillList);
search.addEventListener("keydown", (event) => {
  const [first] = found;
  if ((event.key === "Enter" || event.key === "ArrowDown") && first !== undefined) {
    event.preventDefault();
    select(first, true);
    list.focus();
  }
});
list.addEventListener("keydown", (event) => {
  const at = selected === undefined ? -1 : found.indexOf(selected);
  const to = { ArrowDown: at + 1, ArrowUp: at - 1, Home: 0, End: found.length - 1 }[event.key];
  if (to !== undefined) {
    event.preventDefault();
    const next = found[Math.min(found.length - 1, Math.max(0, to))];
    if (next !== undefined) {
      select(next, true);
    }
  }
});
list.addEventListener("click", ({ target }) => {
  const option = target instanceof Element ? target.closest<HTMLElement>("[data-at]") : null;
  if (option) {
    select(Number(option.dataset["at"]), true);
  }
});
find(".links").addEventListener("click", ({ target }) => {
  const button = target instanceof Element ? target.closest<HTMLElement>("[data-go]") : null;
  if (button) {
    select(Number(button.dataset["go"]), true);
    list.focus();
  }
});

canvas.addEventListener("keydown", (event) => {
  if (event.metaKey || event.ctrlKey || event.altKey) {
    return;
  }
  const step = 60;
  const act = {
    ArrowLeft: () => {
      pan(step, 0);
    },
    ArrowRight: () => {
      pan(-step, 0);
    },
    ArrowUp: () => {
      pan(0, step);
    },
    ArrowDown: () => {
      pan(0, -step);
    },
    "+": () => {
      zoom(1.25);
    },
    "=": () => {
      zoom(1.25);
    },
    "-": () => {
      zoom(0.8);
    },
    "0": fit,
    Escape: () => {
      select(undefined, false);
    },
  }[event.key];
  if (act) {
    event.preventDefault();
    act();
  }
});
canvas.addEventListener(
  "wheel",
  (event) => {
    event.preventDefault();
    if (event.ctrlKey || event.metaKey) {
      const box = canvas.getBoundingClientRect();
      const by = Math.exp(-Math.max(-50, Math.min(50, event.deltaY)) / 100);
      zoom(by, event.clientX - box.left, event.clientY - box.top);
    } else {
      pan(-event.deltaX, -event.deltaY);
    }
  },
  { passive: false },
);

let drag: { x: number; y: number; moved: boolean } | undefined;
canvas.addEventListener("pointerdown", (event) => {
  if (event.button === 0) {
    drag = { x: event.clientX, y: event.clientY, moved: false };
    canvas.setPointerCapture(event.pointerId);
  }
});
canvas.addEventListener("pointermove", (event) => {
  if (drag) {
    const [x, y] = [event.clientX - drag.x, event.clientY - drag.y];
    // A hand is never still: this is a click.
    if (drag.moved || Math.hypot(x, y) > 4) {
      drag = { x: event.clientX, y: event.clientY, moved: true };
      pan(x, y);
    }
  }
});
canvas.addEventListener("pointerup", (event) => {
  if (drag && !drag.moved) {
    // The capture hides what is under the pointer.
    const under = document.elementFromPoint(event.clientX, event.clientY);
    const card = under?.closest<SVGElement>(".card");
    select(card ? Number(card.dataset["at"]) : undefined, false);
  }
  drag = undefined;
});
canvas.addEventListener("pointercancel", () => {
  drag = undefined;
});

new ResizeObserver(() => {
  if (fitted) {
    fit();
  }
}).observe(canvas);

vscode.postMessage({ type: "ready" });
