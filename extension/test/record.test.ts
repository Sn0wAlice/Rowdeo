import assert from "node:assert/strict";
import { test } from "node:test";
import { fieldsOf, isClipboard, onlyObject, withBreaks } from "../webview/record.ts";

test("shows what several rows have in common", () => {
  const rows = [
    ["1", "a", null, undefined],
    ["2", "a", null, undefined],
    ["1", "a", "", undefined],
  ];
  const same = (value: string | undefined): object => ({ value, mixed: false });
  const mixed = { value: undefined, mixed: true };
  // NULL is not an empty text, and a value that comes back is still not the same everywhere.
  assert.deepEqual(fieldsOf(rows, 4), [mixed, same("a"), mixed, same(undefined)]);
  assert.deepEqual(fieldsOf(rows.slice(0, 1), 2), [same("1"), same("a")]);
  assert.deepEqual(fieldsOf([], 2), []);
});

test("keeps the line breaks that a value had", () => {
  assert.equal(withBreaks("a\r\nb", "a\nb\nc"), "a\r\nb\r\nc");
  assert.equal(withBreaks("a\r\nb", "a\r\nb"), "a\r\nb");
  assert.equal(withBreaks("a\nb", "a\nb\nc"), "a\nb\nc");
  assert.equal(withBreaks(null, "a\nb"), "a\nb");
});

test("takes one row out of its list", () => {
  const json = '[\n  {\n    "id": 12345678901234567890,\n    "note": "]\\n  x"\n  }\n]\n';
  assert.equal(onlyObject(json), '{\n  "id": 12345678901234567890,\n  "note": "]\\n  x"\n}');
});

test("lets VS Code see the keys of the clipboard, and no others", () => {
  const press = (key: string, held: "metaKey" | "ctrlKey" | "shiftKey" | null, shiftKey = false) =>
    isClipboard({
      ...{ key, metaKey: held === "metaKey", ctrlKey: held === "ctrlKey", altKey: false },
      shiftKey: shiftKey || held === "shiftKey",
    });
  assert.ok(press("v", "metaKey") && press("V", "ctrlKey") && press("Insert", "shiftKey"));
  assert.ok(press("c", "metaKey") && press("x", "metaKey"));
  assert.ok(!press("v", null) && !press("z", "metaKey") && !press("Enter", null));
  // Copy As…
  assert.ok(!press("c", "metaKey", true));
});
