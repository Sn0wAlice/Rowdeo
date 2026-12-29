// What the side panel says about one row, or about several at once. No page here: this is tested
// alone.

import type { Value } from "./edits.ts";

export interface Field {
  /** Undefined too when the rows do not have the same one. */
  value: Value;
  mixed: boolean;
}

/** The value of each column, where all the rows have the same. */
export function fieldsOf(rows: Iterable<readonly Value[]>, columns: number): Field[] {
  let fields: Field[] | undefined;
  for (const row of rows) {
    fields ??= Array.from({ length: columns }, (_, i) => ({ value: row[i], mixed: false }));
    fields.forEach((field, i) => {
      if (!field.mixed && field.value !== row[i]) {
        fields?.splice(i, 1, { value: undefined, mixed: true });
      }
    });
  }
  return fields ?? [];
}

/** A text area turns every line break into \n: gives back those of the value it had. */
export const withBreaks = (before: Value, typed: string): string =>
  before?.includes("\r\n") ? typed.replace(/\r?\n/g, "\r\n") : typed;

interface Press {
  key: string;
  metaKey: boolean;
  ctrlKey: boolean;
  altKey: boolean;
  shiftKey: boolean;
}

/** VS Code copies, cuts and pastes itself, so a text field must let it see these keys. */
export const isClipboard = ({ key, metaKey, ctrlKey, altKey, shiftKey }: Press): boolean =>
  shiftKey
    ? key === "Insert"
    : (metaKey || ctrlKey) && !altKey && ["c", "v", "x"].includes(key.toLowerCase());

/** The object alone, from the JSON of a list of one row. No text has a line break in JSON. */
export const onlyObject = (json: string): string =>
  json
    .trim()
    .replace(/^\[\n|\n\]$/g, "")
    .replace(/^ {2}/gm, "");
