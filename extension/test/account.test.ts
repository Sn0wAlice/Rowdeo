import assert from "node:assert/strict";
import { test } from "node:test";
import { at, byId, byName, isPartOf } from "../src/account.ts";
import type { Connection } from "../src/messages.ts";

const connection = (id: string, name: string, host = ""): Connection => ({
  ...{ id, name, host, driver: "d1", port: 0, user: "" },
  ...{ tls: "verify", readOnly: true },
});
const account = connection("a", "Mine");
const server = connection("b", "Mine / shop", "localhost");

test("a database of an account has a connection of its own", () => {
  const shop = at(account, ["shop", "orders"]);
  assert.deepEqual([shop.id, shop.name, shop.database], ["a/shop", "Mine / shop", "shop"]);
  assert.deepEqual(byId([account, server], "a/shop"), shop);
  assert.equal(byId([account], "a"), account);
  assert.equal(byId([account], "c/shop"), undefined);
  // It is there already, and the others have none.
  assert.equal(at(shop, ["other"]), shop);
  assert.equal(at(account, []), account);
  assert.equal(at(server, ["shop"]), server);
  assert.ok(isPartOf("a/shop", "a") && isPartOf("a", "a"));
  assert.ok(!isPartOf("ab", "a") && !isPartOf("a", "a/shop"));
});

test("a name that could be two connections gives both", () => {
  assert.deepEqual(
    byName([account, server], "Mine / shop").map(({ id }) => id),
    ["a/shop", "b"],
  );
  assert.deepEqual(byName([account], "Mine"), [account]);
  assert.deepEqual(byName([account], "Mine / "), []);
});
