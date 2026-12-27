import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import { buttonNames, hiddenIn } from "../src/buttons.ts";
import { Preview } from "../src/preview.ts";
import { scrollFor, visibleRows } from "../webview/rows.ts";

test("one preview at a time, until it is kept", () => {
  const preview = new Preview();
  const log: string[] = [];
  const open = (key: string): void => {
    preview.open(
      key,
      () => log.push(`close ${key}`),
      () => log.push(`keep ${key}`),
    );
  };
  open("a");
  open("b");
  // The tab of `a` tells that it is closed after `b` took its place.
  preview.closed("a");
  assert.deepEqual(log, ["close a"]);
  assert.ok(preview.is("b"));
  preview.keep("b");
  preview.keep("b");
  open("c");
  assert.deepEqual(log, ["close a", "keep b"]);
  preview.closed("c");
  open("d");
  assert.deepEqual(log, ["close a", "keep b"]);
});

test("a double click keeps the tab, two slow clicks do not", () => {
  const preview = new Preview();
  let kept = 0;
  const click = (key: string, now: number): void => {
    preview.click(key, now);
    if (!preview.is(key)) {
      preview.open(
        key,
        () => undefined,
        () => kept++,
      );
    }
  };
  click("a", 0);
  click("a", 2000);
  click("b", 2100);
  assert.equal(kept, 0);
  click("b", 2300);
  assert.equal(kept, 1);
});

test("scrolls only as far as needed, also when the scrollbar is scaled", () => {
  assert.equal(scrollFor(3, 100, 20, 0, 200), 0);
  assert.equal(scrollFor(10, 100, 20, 0, 200), 20);
  assert.equal(scrollFor(2, 100, 20, 600, 200), 40);
  // Narrower than one row.
  assert.equal(scrollFor(5, 100, 200, 0, 90), 1000);
  const count = 5_000_000;
  for (const index of [0, 1_234_567, count - 1]) {
    const top = scrollFor(index, count, 200, 15_000_000, 1000);
    const view = visibleRows(count, 200, top, 1000);
    assert.ok(view.first <= index && index < view.last, String(index));
  }
});

test("the setting offers the buttons that exist, and nothing else is hidden", () => {
  const manifest = JSON.parse(
    readFileSync(new URL("../package.json", import.meta.url), "utf8"),
  ) as {
    contributes: {
      configuration: { properties: Record<string, { items?: { enum: string[] } }> };
    };
  };
  const { properties } = manifest.contributes.configuration;
  assert.deepEqual(properties["rowdeo.grid.hiddenButtons"]?.items?.enum, buttonNames);
  assert.deepEqual(hiddenIn(["pivot", "chooseButtons", 3]), ["pivot"]);
  assert.deepEqual(hiddenIn("pivot"), []);
});
