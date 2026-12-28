import assert from "node:assert/strict";
import { test } from "node:test";
import type { Migration, MigrationHistory, MigrationState } from "../src/messages.ts";
import { foldersOf } from "../src/migrationFiles.ts";
import { compared, dateOf, grouped, nameOf, summary } from "../webview/migrating.ts";

const one = (state: MigrationState, version: string | null = null): Migration => ({
  state,
  version,
  name: "add users",
  file: null,
  at: null,
  log: null,
});
const history = (states: MigrationState[], files: number | null): MigrationHistory => ({
  tool: "flyway",
  table: "flyway_schema_history",
  files,
  migrations: states.map((state) => one(state)),
  error: null,
});

test("a folder of migrations comes from the names of the files", () => {
  assert.deepEqual(
    foldersOf("flyway", [
      "/w/api/src/main/resources/db/migration/V1__a.sql",
      "/w/api/src/main/resources/db/migration/deep/V2__b.sql",
      "/w/sql/V1__a.sql",
      "/w/sql/more/R__b.sql",
      "/w/sql2/V1__a.sql",
    ]),
    ["/w/api/src/main/resources/db/migration", "/w/sql", "/w/sql2"],
  );
  assert.deepEqual(foldersOf("prisma", ["/w/prisma/migrations/1_a/migration.sql"]), [
    "/w/prisma/migrations",
  ]);
  assert.deepEqual(
    foldersOf("rails", [
      "/w/db/migrate/1_a.rb",
      "/w/db/migrate/x/2_b.rb",
      "/w/db/logs_migrate/1_a.rb",
    ]),
    ["/w/db/logs_migrate", "/w/db/migrate"],
  );
});

test("a summary says what matters first, and nothing of what is not known", () => {
  const states: MigrationState[] = ["applied", "unchecked", "again", "failed", "missing"];
  assert.deepEqual(summary(history(states, 3)), [
    "1 failed",
    "1 pending",
    "1 not the same as the files",
    "2 applied",
  ]);
  assert.deepEqual(summary(history(["applied"], 1)), ["Nothing pending", "1 applied"]);
  for (const files of [null, 0]) {
    assert.deepEqual(summary(history(["applied"], files)), ["1 applied"]);
    assert.match(compared(history([], files), ["sql"], 0).text, /^Pending ones are not known/);
  }
  assert.match(compared(history([], null), undefined, 3).text, /has 3 folders/);
  assert.equal(compared(history([], 1), ["sql"], 0).text, "Compared with 1 file in sql");
});

test("the last one that ran comes first, with its place", () => {
  const { migrations } = history(["applied", "pending", "applied"], 1);
  assert.deepEqual(
    grouped(migrations, "applied").map(([at]) => at),
    [2, 0],
  );
  assert.equal(nameOf(one("applied", "1.2")), "1.2 · add users");
  assert.equal(dateOf("1767225600000"), "2026-01-01 00:00:00 UTC");
  assert.equal(dateOf("2026-01-01 00:00:00+00"), "2026-01-01 00:00:00+00");
});
