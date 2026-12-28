import assert from "node:assert/strict";
import { test } from "node:test";
import type { Access, Account, AccountKind, Who } from "../src/messages.ts";
import {
  done,
  facts,
  grouped,
  joinable,
  nameOf,
  offers,
  question,
  rightText,
} from "../webview/admitting.ts";

const who = (kind: AccountKind, name: string, place: string | null = null): Who => ({
  kind,
  name,
  place,
});
const account = (one: Who, more: Partial<Account> = {}): Account => ({
  who: one,
  facts: [],
  roles: [],
  fixed: null,
  me: false,
  ...more,
});
const access: Access = {
  makers: [
    { kind: "user", password: "optional", place: null },
    { kind: "role", password: "none", place: null },
  ],
  scopes: [
    { name: "table", label: "A table", at: ["table"], to: ["user", "everyone"], privileges: [] },
  ],
  wakes: false,
};

test("what the server made for itself comes last", () => {
  const all = [
    account(who("role", "pg_monitor"), { fixed: "No." }),
    account(who("role", "Readers")),
    account(who("user", "root"), { fixed: "No.", me: true }),
    account(who("user", "ada", "%")),
    account(who("everyone", "PUBLIC")),
  ];
  const names = (text: string): [string, string[]][] =>
    grouped(all, text).map(([label, group]) => [label, group.map((one) => nameOf(one.who))]);
  assert.deepEqual(names(""), [
    ["Users", ["root", "ada @ %"]],
    ["Roles", ["Readers", "PUBLIC"]],
    ["Built-in", ["pg_monitor"]],
  ]);
  assert.deepEqual(names(" read"), [["Roles", ["Readers"]]]);
});

test("offers only what can be done", () => {
  assert.deepEqual(offers(account(who("user", "ada")), access), [
    "grant",
    "join",
    "password",
    "drop",
  ]);
  assert.deepEqual(offers(account(who("user", "ada"), { me: true }), access), [
    "grant",
    "join",
    "password",
  ]);
  assert.deepEqual(offers(account(who("role", "readers")), access), ["join", "drop"]);
  assert.deepEqual(offers(account(who("everyone", "PUBLIC")), access), ["grant"]);
  assert.deepEqual(offers(account(who("user", "ada"), { fixed: "No." }), access), []);
});

test("an account only joins the roles of its side", () => {
  const readers = who("role", "readers");
  const all = [
    account(readers),
    account(who("role", "writers")),
    account(who("serverRole", "sysadmin")),
    account(who("user", "ada")),
  ];
  const names = (one: Account): string[] => joinable(one, all).map((role) => role.who.name);
  const ada = account(who("user", "ada"), {
    roles: [{ role: readers, asleep: false, detail: null }],
  });
  assert.deepEqual(names(ada), ["writers"]);
  assert.deepEqual(names(account(readers)), ["writers"]);
  assert.deepEqual(names(account(who("login", "ada"))), ["sysadmin"]);
});

test("a line says who uses it and its first roles", () => {
  const roles = ["a", "b", "c", "d"].map((name) => ({
    role: who("role", name),
    asleep: false,
    detail: null,
  }));
  const said = facts(account(who("user", "ada"), { roles, me: true, facts: ["Locked"] }));
  assert.equal(said, "used by this connection · in a, b, c and 1 more · Locked");
  const right = { privileges: ["SELECT"], on: "t", scope: null, path: [], grantable: false };
  assert.equal(rightText({ ...right, denied: true }), "Forbidden: SELECT");
});

test("the question names both, says what is hidden, then shows the SQL", () => {
  const ada = who("user", "ada");
  const review = { sql: "ALTER ROLE ada", notes: ["A note."], hides: true, state: "" };
  const change = { type: "password", who: ada, password: "hunter2" } as const;
  const asked = question(change, review, "Shop");
  assert.equal(asked.message, "Change the password of the user ada?");
  assert.ok(!JSON.stringify(asked).includes("hunter2"));
  assert.match(asked.detail, /^Connection: Shop\n\nA note\.\n\nThe password is hidden here\./);
  assert.ok(asked.detail.endsWith("\n\nALTER ROLE ada"));
  const drop = question({ type: "drop", who: ada }, { ...review, hides: false }, "Shop");
  assert.equal(drop.message, "Drop the user ada?");
  assert.match(drop.detail, /This cannot be undone\.\n\nA note\.\n\nALTER/);
  assert.equal(done({ type: "drop", who: ada }, "Shop"), "Dropped the user ada on Shop.");
});
