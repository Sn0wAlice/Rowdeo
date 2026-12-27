import type { Exploration, Part } from "../src/messages.ts";
import {
  coverage,
  findings,
  hasFrequent,
  label,
  lookOf,
  makeup,
  share,
  short,
  statsOf,
  type Bin,
  type Frequent,
  type Stats,
} from "./stats.ts";
import { icon } from "./ui.ts";
import { number, plural } from "./viewer.ts";

type Explored = Exploration["columns"][number];

interface Options {
  onFilter: (sql: string) => void;
  onClear: () => void;
  onWhole: () => void;
  /** Opens the filter of a column. */
  onColumn: (column: Explored) => void;
  /** Whether a column can be filtered, and is. */
  stateOf: (column: string) => "possible" | "set" | undefined;
}

export interface Dashboard {
  /** The numbers on screen are being counted again. */
  wait(): void;
  start(exploration: Exploration, filtered: boolean): void;
  add(index: number, parts: Part[]): void;
  /** Nothing more comes: says what stands out in what was counted. */
  finish(): void;
  /** After a change of what can be filtered. */
  showFilters(): void;
  /** Rows counted, once a column is known. */
  readonly rows: number | undefined;
  readonly partial: boolean;
  readonly known: number;
  readonly columns: number;
  close(): void;
}

/** Database content only ever goes through `textContent`: it cannot become markup. */
function element(tag: string, className = "", text = ""): HTMLElement {
  const made = document.createElement(tag);
  made.className = className;
  made.textContent = text;
  return made;
}

function button(className: string, text: string, run: () => void): HTMLButtonElement {
  const made = document.createElement("button");
  made.type = "button";
  made.className = className;
  made.textContent = text;
  made.addEventListener("click", run);
  return made;
}

/** A table as a dashboard: totals, what stands out, and a card per column. */
export function createDashboard(host: HTMLElement, options: Options): Dashboard {
  const page = element("section", "explore");
  page.tabIndex = 0;
  page.ariaLabel = "Explore";
  const scope = element("div", "scope");
  const facts = element("dl", "facts");
  const found = element("div", "found");
  const cards = element("div", "cards");
  page.append(scope, facts, found, cards);
  host.append(page);

  const dialog = document.createElement("dialog");
  dialog.className = "chart";
  dialog.setAttribute("aria-labelledby", "chart-title");
  document.body.append(dialog);
  // A click next to the dialog.
  dialog.addEventListener("click", (event) => {
    if (event.target === dialog) {
      dialog.close();
    }
  });

  let exploration: Exploration = { scope: { type: "whole" }, total: null, columns: [] };
  let filtered = false;
  let counting = false;
  let stats: Stats[] = [];
  let last: Part[] = [];

  /** A button that goes away once chosen: the focus stays on the page. */
  const action = (text: string, run: () => void): HTMLElement =>
    button("secondary", text, () => {
      page.focus();
      run();
    });
  const filterBy = (sql: string): void => {
    dialog.close();
    // The card that had the focus is about to change.
    page.focus();
    options.onFilter(sql);
  };

  /** Bars from a common baseline. As buttons, one stop for Tab, then the arrow keys. */
  function bars(
    column: Explored,
    { bins, rows }: Stats,
    say?: (text: string) => void,
  ): HTMLElement {
    const box = element("div", "bars");
    const most = Math.max(...bins.map(({ count }) => count), 1);
    const words = ({ low, high, count }: Bin): string =>
      `${label(column, low)} to ${label(column, high)}: ${plural(count, "row")}, ${share(count, rows)}`;
    box.append(
      ...bins.map((bin, index) => {
        const bar = say
          ? button("bar", "", () => {
              if (bin.filter !== null) {
                filterBy(bin.filter);
              }
            })
          : element("span", "bar");
        const fill = element("span", "fill");
        fill.style.height = `${String((100 * bin.count) / most)}%`;
        fill.classList.toggle("some", bin.count > 0);
        bar.append(fill);
        if (say) {
          bar.ariaLabel = `${words(bin)}. Show only these rows`;
          bar.tabIndex = index === 0 ? 0 : -1;
          bar.addEventListener("focus", () => {
            say(words(bin));
          });
          bar.addEventListener("pointerenter", () => {
            say(words(bin));
          });
        }
        return bar;
      }),
    );
    if (!say) {
      box.ariaHidden = "true";
      return box;
    }
    box.role = "group";
    box.ariaLabel = `Rows by ${column.name}`;
    box.addEventListener("keydown", (event) => {
      const all = [...box.querySelectorAll<HTMLElement>(".bar")];
      const at = all.findIndex((bar) => bar === document.activeElement);
      const to = { ArrowLeft: at - 1, ArrowRight: at + 1, Home: 0, End: all.length - 1 }[event.key];
      const next = to === undefined ? undefined : all[to];
      if (next) {
        event.preventDefault();
        all.forEach((bar) => (bar.tabIndex = bar === next ? 0 : -1));
        next.focus();
      }
    });
    return box;
  }

  /** The bounds under the bars. */
  function axis(column: Explored, { bins }: Stats): HTMLElement {
    const line = element("div", "axis");
    line.append(
      element("span", "", label(column, bins[0]?.low ?? "")),
      element("span", "", label(column, bins.at(-1)?.high ?? "")),
    );
    return line;
  }

  function list(column: Explored, { rows }: Stats, values: Frequent[]): HTMLElement {
    const box = element("ul", "values");
    for (const { text, count, filter } of values) {
      const shown = text === "" ? "(empty text)" : label(column, text);
      const line = button("frequent", "", () => {
        if (filter !== null) {
          filterBy(filter);
        }
      });
      line.disabled = filter === null;
      line.title = `${text}\n${plural(count, "row")}`;
      line.ariaLabel = `${shown}: ${plural(count, "row")}, ${share(count, rows)}. Show only these rows`;
      const track = element("span", "track");
      const fill = element("span", "fill some");
      fill.style.width = `${String((100 * count) / rows)}%`;
      track.append(fill);
      line.append(
        element("span", text === "" ? "text muted" : "text", shown),
        element("span", "muted", share(count, rows)),
        track,
      );
      const item = element("li");
      item.append(line);
      box.append(item);
    }
    return box;
  }

  const summary = ({ rows, filled, distinct }: Stats): string =>
    [
      `${share(filled, rows)} filled`,
      ...(distinct === undefined ? [] : [`${short(distinct)} distinct`]),
    ].join(" · ");

  function showChart(index: number): void {
    const [column, known] = [exploration.columns[index], stats[index]];
    if (!column || !known) {
      return;
    }
    const title = element("h2");
    title.id = "chart-title";
    title.append(element("span", "", column.name), element("small", "muted", column.typeName));
    const close = button("close quiet square", "", () => {
      dialog.close();
    });
    close.innerHTML = icon("close");
    close.ariaLabel = close.title = "Close";
    const head = element("header");
    head.append(title, close);
    const body = element("div", "body");
    const numbers = [
      ["Lowest", known.min],
      ["Mean", known.mean],
      ["Highest", known.max],
    ]
      .filter((pair): pair is [string, string] => pair[1] !== undefined)
      .map(([name, text]) => `${name} ${label(column, text)}`);
    const covered = coverage(exploration, known.rows, filtered);
    body.append(element("p", "muted", [summary(known), ...numbers].join(" · ")));
    if (known.bins.length > 1) {
      const hint = "Point at a bar to read it. Click it to keep only its rows.";
      const reading = element("p", "reading", hint);
      const plot = element("div", "plot");
      const top = Math.max(...known.bins.map(({ count }) => count));
      plot.append(
        element("span", "top muted", short(top)),
        bars(column, known, (text) => {
          reading.textContent = text;
        }),
      );
      body.append(reading, plot, axis(column, known));
    }
    if (hasFrequent(known)) {
      const name = known.distinct === known.values.length ? "Values" : "Most frequent values";
      body.append(element("h3", "", name), list(column, known, known.values));
    } else {
      body.append(element("p", "none muted", words(column, known)));
    }
    if (makeup(known) !== "") {
      body.append(element("h3", "", "Types"), list(column, known, known.types));
      if (known.empty > 0) {
        body.append(element("p", "muted", `Empty: ${plural(known.empty, "row")}`));
      }
    }
    body.append(element("p", "covers muted", `${covered.text}.`));
    dialog.replaceChildren(head, body);
    dialog.showModal();
  }

  /** Where there is nothing to draw. */
  function words({ measure }: Explored, { rows, filled, distinct, types }: Stats): string {
    if (rows === 0) {
      return "No rows";
    }
    if (filled === 0) {
      return types.some(({ text }) => text === "missing") ? "Only null or missing" : "Only NULL";
    }
    return measure === "other"
      ? "Values of this type are not compared"
      : rows > 1 && distinct === filled
        ? "Every value is different"
        : "No value is frequent";
  }

  function showFunnel(funnel: HTMLElement, column: string): void {
    const state = options.stateOf(column);
    funnel.hidden = !state;
    funnel.classList.toggle("on", state === "set");
    funnel.innerHTML = icon(state === "set" ? "filtered" : "filter");
    funnel.title = `${state === "set" ? "Change the filter of" : "Filter"} ${column}`;
    funnel.ariaLabel = funnel.title;
  }

  function card(index: number): HTMLElement {
    const box = element("article");
    const [column, known] = [exploration.columns[index], stats[index]];
    if (!column) {
      return box;
    }
    const open = button("open", "", () => {
      showChart(index);
    });
    open.disabled = !known;
    const name = element("h3");
    name.append(open);
    open.append(
      element("span", "name", column.name),
      element("span", "type muted", column.typeName),
    );
    open.title = `${column.name}: open the chart`;
    const funnel = button("funnel quiet square", "", () => {
      options.onColumn(column);
    });
    name.append(funnel);
    showFunnel(funnel, column.name);
    box.append(name);
    if (!known) {
      box.append(element("p", "muted", counting ? "Counting…" : "Not counted"));
      return box;
    }
    const look = lookOf(column, known);
    if (look === "bins") {
      const plot = element("div", "small");
      plot.append(bars(column, known), axis(column, known));
      // The name above does the same from the keyboard.
      plot.addEventListener("click", () => {
        showChart(index);
      });
      box.append(plot);
    } else if (look === "values") {
      box.append(list(column, known, known.values.slice(0, 4)));
    } else {
      box.append(element("p", "muted", words(column, known)));
    }
    const footer = element("footer", "muted", summary(known));
    if (makeup(known) !== "") {
      footer.append(element("div", "", makeup(known)));
    }
    box.append(footer);
    return box;
  }

  function fact(name: string, text: string, detail = ""): HTMLElement {
    const box = element("div");
    box.append(element("dt", "muted", name), element("dd", "", text));
    if (detail !== "") {
      box.append(element("dd", "muted", detail));
    }
    return box;
  }

  function showTotals(): void {
    const known = stats.filter(Boolean);
    const [first] = known;
    if (!first) {
      return;
    }
    const covered = coverage(exploration, first.rows, filtered);
    scope.replaceChildren(element("b", "", covered.text));
    if (covered.partial) {
      scope.append(action("Read All Rows", options.onWhole));
    }
    if (filtered) {
      scope.append(action("Clear Filter", options.onClear));
    }
    const all = [fact(covered.partial ? "Rows read" : "Rows", number.format(first.rows))];
    const time = exploration.columns.findIndex(
      ({ measure }, i) => measure === "time" && stats[i]?.min !== undefined,
    );
    const [column, period] = [exploration.columns[time], stats[time]];
    if (column && period) {
      const day = (text = ""): string => label(column, text).split(" ")[0] ?? "";
      const [from, to] = [day(period.min), day(period.max)];
      all.push(fact("Period", from === to ? from : `${from} to ${to}`, column.name));
    }
    const filled = known.reduce((sum, column) => sum + column.filled, 0);
    all.push(
      fact("Filled", share(filled, first.rows * known.length)),
      fact("Columns", String(exploration.columns.length)),
    );
    facts.replaceChildren(...all);
  }

  return {
    get rows() {
      return stats.find(Boolean)?.rows;
    },
    get partial() {
      return coverage(exploration, this.rows ?? 0, filtered).partial;
    },
    get known() {
      return stats.filter(Boolean).length;
    },
    get columns() {
      return exploration.columns.length;
    },
    showFilters() {
      exploration.columns.forEach(({ name }, index) => {
        const funnel = cards.children[index]?.querySelector<HTMLElement>(".funnel");
        if (funnel) {
          showFunnel(funnel, name);
        }
      });
    },
    wait() {
      page.classList.add("waiting");
    },
    start(next, hasFilter) {
      exploration = next;
      filtered = hasFilter;
      counting = true;
      stats = [];
      last = [];
      scope.replaceChildren(element("b", "", "Counting…"));
      facts.replaceChildren();
      found.replaceChildren();
      cards.replaceChildren(...next.columns.map((_, index) => card(index)));
      page.classList.remove("waiting");
    },
    add(index, parts) {
      if (index >= exploration.columns.length) {
        last = parts;
        return;
      }
      stats[index] = statsOf(parts);
      // Only this one: the focus may be on another card.
      cards.children[index]?.replaceWith(card(index));
      showTotals();
    },
    finish() {
      page.classList.remove("waiting");
      if (!counting) {
        return;
      }
      counting = false;
      exploration.columns.forEach((_, index) => {
        if (!stats[index]) {
          cards.children[index]?.replaceWith(card(index));
        }
      });
      if (stats.filter(Boolean).length === 0) {
        scope.replaceChildren();
      }
      const all = findings(exploration.columns, stats, last);
      if (all.length === 0) {
        return;
      }
      const lines = all.map(({ text, column }) => {
        const line = element("li");
        line.append(
          column === undefined
            ? element("span", "", text)
            : button("finding", text, () => {
                showChart(column);
              }),
        );
        return line;
      });
      const title = this.partial ? "What stands out in these rows" : "What stands out";
      const lists = element("ul");
      lists.append(...lines);
      found.replaceChildren(element("h2", "", title), lists);
    },
    close() {
      dialog.close();
    },
  };
}
