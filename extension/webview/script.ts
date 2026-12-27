import type { Statement } from "../src/messages.ts";
import { visibleRows, type Rows } from "./rows.ts";
import { stepOf, type RunState } from "./steps.ts";
import { icon } from "./ui.ts";
import { duration, number } from "./viewer.ts";

const ROW_HEIGHT = 26;

/** What the list shows. */
export interface Script {
  statements: Statement[];
  given: (Rows | undefined)[];
  /** Milliseconds, for those that are over. */
  times: number[];
  state: RunState;
}

interface Options {
  /** Shows the rows of a statement. */
  open(index: number): void;
  goTo(line: number): void;
}

export interface ScriptList {
  /** Undefined hides the list. */
  show(script: Script | undefined): void;
  /** Something changed in what it shows. */
  draw(): void;
}

/** The statements of a script, one per line. A dump has thousands: only those in view exist. */
export function createScript(host: HTMLElement, options: Options): ScriptList {
  const box = document.createElement("div");
  const space = document.createElement("div");
  const list = document.createElement("div");
  box.className = "script";
  box.hidden = true;
  list.setAttribute("role", "list");
  list.setAttribute("aria-label", "Statements");
  space.append(list);
  box.append(space);
  host.append(box);

  let script: Script | undefined;
  /** Until the user scrolls, the statement that runs stays in view. */
  let following = true;
  let pending = 0;

  function row(shown: Script, index: number): HTMLElement {
    const { statements, given, times, state } = shown;
    const statement = statements[index];
    const rows = given[index];
    const step = stepOf(index, times.length, state, statement, rows);
    const line = document.createElement("div");
    line.className = `step ${step.icon}`;
    line.setAttribute("role", "listitem");
    line.setAttribute("aria-setsize", String(statements.length));
    line.setAttribute("aria-posinset", String(index + 1));
    line.innerHTML = `<span class="mark">${step.icon === "none" ? "" : icon(step.icon)}</span>
      <button class="line quiet" title="Go to this line"></button><span class="sql"></span><span class="result"></span><span class="time"></span>`;
    const at = line.querySelector<HTMLElement>(".line");
    const result = line.querySelector<HTMLElement>(".result");
    const time = times[index];
    if (at && result && statement) {
      at.textContent = `Line ${number.format(statement.line)}`;
      at.dataset["line"] = String(statement.line);
      line.querySelector(".sql")?.append(statement.text);
      line.title = statement.text;
      if (rows?.columns.length) {
        const open = document.createElement("button");
        open.className = "quiet";
        open.dataset["open"] = String(index);
        open.title = "Show these rows";
        open.textContent = step.text;
        result.append(open);
      } else {
        result.textContent = step.text;
      }
      line.querySelector(".time")?.append(time === undefined ? "" : duration(time));
    }
    return line;
  }

  function redraw(): void {
    pending = 0;
    if (!script || box.hidden) {
      return;
    }
    const { statements, times } = script;
    if (following) {
      // One more line shows what comes next.
      const bottom = (Math.min(times.length + 2, statements.length) + 0.5) * ROW_HEIGHT;
      const top = Math.max(0, bottom - box.clientHeight);
      space.style.height = `${String(visibleRows(statements.length, ROW_HEIGHT, 0, 1).height)}px`;
      if (box.scrollTop < top) {
        box.scrollTop = top;
      }
    }
    const view = visibleRows(statements.length, ROW_HEIGHT, box.scrollTop, box.clientHeight);
    space.style.height = `${String(view.height)}px`;
    list.style.transform = `translateY(${String(view.top)}px)`;
    const { line, open } = list.contains(document.activeElement)
      ? (document.activeElement as HTMLElement).dataset
      : {};
    const lines: HTMLElement[] = [];
    for (let index = view.first; index < view.last; index++) {
      lines.push(row(script, index));
    }
    list.replaceChildren(...lines);
    const held = open === undefined ? `[data-line="${line ?? ""}"]` : `[data-open="${open}"]`;
    list.querySelector<HTMLElement>(held)?.focus({ preventScroll: true });
  }

  /** Many statements may end between two frames. */
  function draw(): void {
    pending ||= requestAnimationFrame(redraw);
  }

  for (const gesture of ["wheel", "pointerdown", "keydown"]) {
    box.addEventListener(gesture, () => (following = false), { passive: true });
  }
  box.addEventListener("scroll", draw);
  new ResizeObserver(draw).observe(box);
  box.addEventListener("click", (event) => {
    const { line, open } = (event.target as HTMLElement).closest("button")?.dataset ?? {};
    if (line !== undefined) {
      options.goTo(Number(line));
    } else if (open !== undefined) {
      options.open(Number(open));
    }
  });

  return {
    draw,
    show: (next) => {
      if (next?.statements !== script?.statements) {
        following = true;
        box.scrollTop = 0;
      }
      script = next ?? script;
      box.hidden = !next;
      draw();
    },
  };
}
