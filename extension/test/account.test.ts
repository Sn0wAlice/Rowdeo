import assert from "node:assert/strict";
import { test } from "node:test";
import { at, byId, byName, isPartOf, isPlaced, keptId } from "../src/account.ts";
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
  // It is there already.
  assert.equal(at(shop, ["other"]), shop);
  assert.equal(at(account, []), account);
  const whole = { ...account, database: "shop" };
  assert.equal(at(whole, ["other"]), whole);
  assert.equal(keptId(whole), "a");
  assert.ok(isPartOf("a/shop", "a") && isPartOf("a", "a"));
  assert.ok(!isPartOf("ab", "a") && !isPartOf("a", "a/shop"));
});

test("so has a database of a server, whatever its name", () => {
  for (const name of ["shop", "a/b c", "été / 1", "/"]) {
    const placed = at(server, [name, "orders"]);
    assert.deepEqual([placed.name, placed.database], [`Mine / shop / ${name}`, name]);
    assert.ok(isPlaced(placed) && isPartOf(placed.id, "b") && !isPlaced(server));
    assert.deepEqual(byId([account, server], keptId(placed)), placed);
  }
  const file = { ...server, file: "/tmp/a.db" };
  assert.equal(at(file, ["main"]), file);
});

test("a file stays in its database when the connection gets another one", () => {
  assert.equal(keptId(server), "b");
  const first = { ...server, database: "shop" };
  // The database where the connection starts shares its session.
  assert.equal(at(first, ["shop"]), first);
  assert.equal(keptId(first), "b/shop");
  assert.equal(byId([first], keptId(first)), first);
  const edited = { ...server, database: "other" };
  assert.equal(byId([edited], keptId(first))?.database, "shop");
});

test("a name that could be two connections gives both", () => {
  assert.deepEqual(
    byName([account, server], "Mine / shop").map(({ id }) => id),
    ["a/shop", "b"],
  );
  assert.deepEqual(byName([account], "Mine"), [account]);
  assert.deepEqual(byName([account], "Mine / "), []);
  // Documents only name the databases of an account.
  assert.deepEqual(byName([server], "Mine / shop / x"), []);
});
