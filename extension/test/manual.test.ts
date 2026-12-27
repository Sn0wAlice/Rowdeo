import assert from "node:assert/strict";
import { test } from "node:test";
import { describe, epilogue, shownOf, type Open } from "../src/manual.ts";

const shop: Open = { connection: "1", name: "shop", state: "open" };
const bank: Open = { connection: "2", name: "bank", state: "failed" };

test("an open transaction shows whatever the file, that of the file first", () => {
  assert.equal(shownOf([], "1"), undefined);
  assert.equal(shownOf([shop, bank], "2"), bank);
  assert.equal(shownOf([shop, bank], "3"), shop);
  assert.equal(shownOf([shop, bank], undefined), shop);
});

test("the status bar names the connection, and says when only a rollback is left", () => {
  assert.equal(describe(shop, 1, "2").text, "$(git-commit) Transaction open: shop");
  assert.equal(describe(shop, 1, "1").text, "$(git-commit) Transaction open");
  const { text, tooltip } = describe(bank, 2, undefined);
  assert.equal(text, "$(error) Transaction failed: bank (+1)");
  assert.match(tooltip, /only be rolled back/);
  assert.match(tooltip, /2 transactions/);
});

test("a commit cut short is never said to be rolled back", () => {
  const [open, committing] = epilogue({ shop: "open", bank: "committing" }, "its window closed");
  assert.match(open ?? "", /shop when its window closed.*rolled back/);
  assert.match(committing ?? "", /bank.*Look at the data/);
  assert.doesNotMatch(committing ?? "", /rolled back/);
  assert.deepEqual(epilogue({}, "x"), []);
});
