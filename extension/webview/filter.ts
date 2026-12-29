import type { Column, FilterColumn, Test } from "../src/messages.ts";
import { icon, showMessage } from "./ui.ts";
import { choicesOf, fieldsOf, testOf, type Answer, type Choice } from "./where.ts";

interface Options {
  /** Asks the driver for the condition: the answer comes back with the same `id`. */
  ask: (request: { id: number; column: string; test: Test }) => void;
  /** Without a condition, the column has no filter any more. */
  onFilter: (column: string, condition: { answer: Answer; sql: string } | undefined) => void;
  /** Why `apply` did nothing. */
  onError?: (message: string) => void;
}

export interface FilterDialog {
  open(column: FilterColumn, days: boolean, typeName: string, before: Answer | undefined): void;
  /** Without opening the dialog. */
  apply(column: FilterColumn, answer: Answer): void;
  answer(id: number, filter: string | null, error: string): void;
}

/** What the numbers of all servers look like. */
const NUMBER = String.raw`\s*[+\-]?(\d+\.?\d*([eE][+\-]?\d+)?|\.\d+([eE][+\-]?\d+)?|NaN|Infinity)\s*`;

/** The filter of one column, in a dialog. */
export function createFilterDialog({ ask, onFilter, onError }: Options): FilterDialog {
  const dialog = document.createElement("dialog");
  dialog.className = "filterer";
  dialog.setAttribute("aria-labelledby", "filter-title");
  dialog.innerHTML = `
  <form>
    <h2 id="filter-title"><span></span><small class="muted"></small></h2>
    <div class="body">
      <span class="select"><select aria-label="Condition"></select>${icon("chevron")}</span>
      <label class="first"><span></span><input autocomplete="off" spellcheck="false"></label>
      <label class="second"><span>To</span><input autocomplete="off" spellcheck="false"></label>
      <p class="hint muted">Leave one empty for no limit on that side.</p>
      <div class="message" role="alert" hidden></div>
    </div>
    <div class="buttons">
      <button type="button" class="remove secondary">Remove Filter</button>
      <button type="submit" class="set">Filter</button>
    </div>
  </form>`;
  document.body.append(dialog);
  const part = <T extends HTMLElement>(selector: string): T => {
    const found = dialog.querySelector<T>(selector);
    if (!found) {
      throw new Error(`no ${selector}`);
    }
    return found;
  };
  const select = part<HTMLSelectElement>("select");
  const first = part<HTMLInputElement>(".first input");
  const second = part<HTMLInputElement>(".second input");
  const message = part(".message");
  const set = part<HTMLButtonElement>(".set");

  let column: Pick<Column, "name"> = { name: "" };
  let id = 0;
  /** Waiting for its condition. */
  let asked: Answer | undefined;

  function showFields(): void {
    const choice = select.value as Choice;
    const count = fieldsOf(choice);
    part(".first").hidden = count === 0;
    part(".second").hidden = part(".hint").hidden = count < 2;
    part(".first span").textContent = count === 2 ? "From" : "Value";
    for (const input of [first, second]) {
      const type = choice === "dates" ? "date" : "text";
      if (input.type !== type) {
        input.value = "";
        input.type = type;
      }
      // Hidden, it must not keep the form from being sent.
      input.disabled = count === 0 || (input === second && count < 2);
      input.inputMode = isNumber() ? "decimal" : "text";
      input.pattern = isNumber() ? NUMBER : ".*";
      input.title = isNumber() ? "A number, such as 12.5" : "";
    }
    // An empty text is a value like another one, but no number.
    first.required = choice === "contains" || (count === 1 && isNumber());
    showEnds();
  }

  let measure: FilterColumn["measure"] = "value";
  const isNumber = (): boolean => measure === "number";

  /** One of the two is enough, in the right order. */
  function showEnds(): void {
    if (fieldsOf(select.value as Choice) === 2) {
      first.required = second.value === "";
    }
    second.min = first.type === "date" ? first.value : "";
  }

  select.addEventListener("change", () => {
    showMessage(message, "error", "");
    showFields();
  });
  dialog.addEventListener("input", showEnds);
  dialog.addEventListener("close", () => {
    asked = undefined;
  });
  dialog.addEventListener("click", (event) => {
    if (event.target === dialog) {
      dialog.close();
    }
  });
  part(".remove").addEventListener("click", () => {
    dialog.close();
    onFilter(column.name, undefined);
  });
  part("form").addEventListener("submit", (event) => {
    event.preventDefault();
    const clean = (text: string): string => (isNumber() ? text.trim() : text);
    asked = {
      choice: select.value as Choice,
      first: clean(first.value),
      second: clean(second.value),
    };
    showMessage(message, "error", "");
    set.disabled = true;
    ask({ id: ++id, column: column.name, test: testOf(asked) });
  });

  return {
    open(next, days, typeName, before) {
      column = next;
      measure = next.measure;
      part("h2 span").textContent = `Filter ${next.name}`;
      part("h2 small").textContent = typeName;
      select.replaceChildren(
        ...choicesOf(next, days).map(({ choice, label }) => new Option(label, choice)),
      );
      select.value = before?.choice ?? select.options[0]?.value ?? "";
      showFields();
      first.value = before?.first ?? "";
      second.value = before?.second ?? "";
      showEnds();
      part(".remove").hidden = !before;
      set.disabled = false;
      showMessage(message, "error", "");
      dialog.showModal();
      (fieldsOf(select.value as Choice) > 0 ? first : select).focus();
    },
    apply(next, answer) {
      column = next;
      asked = answer;
      ask({ id: ++id, column: next.name, test: testOf(answer) });
    },
    answer(answered, filter, error) {
      if (!asked || answered !== id) {
        return;
      }
      const answer = asked;
      asked = undefined;
      set.disabled = false;
      if (filter === null) {
        if (dialog.open) {
          showMessage(message, "error", error);
        } else {
          onError?.(error);
        }
        return;
      }
      dialog.close();
      onFilter(column.name, { answer, sql: filter });
    },
  };
}
