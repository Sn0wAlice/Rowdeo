// With the real sidecar (`cargo build`) and the PostgreSQL of testdata/postgres/compose.yml.

import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { readFileSync, watch } from "node:fs";
import { mkdtemp, readdir, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { test } from "node:test";
import { complete } from "../src/complete.ts";
import { History, type Remembered } from "../src/history.ts";
import type { Node } from "../src/messages.ts";
import { Sidecar } from "../src/sidecar.ts";

const path = fileURLToPath(new URL("../../target/debug/rowdeo-sidecar", import.meta.url));

function start(): { sidecar: Sidecar; crashes: () => number } {
  let crashes = 0;
  const sidecar = new Sidecar({
    path,
    log: () => undefined,
    onCrash: () => {
      crashes++;
    },
  });
  return { sidecar, crashes: () => crashes };
}

interface Connected {
  sessionId: string;
  location: string[];
}

async function connect(sidecar: Sidecar): Promise<string> {
  return (await open(sidecar)).sessionId;
}

function open(sidecar: Sidecar): Promise<Connected> {
  const config = {
    host: "127.0.0.1",
    port: 55432,
    user: "rowdeo",
    password: "rowdeo_dev",
    database: "rowdeo",
    tls: "disable",
  };
  const params = { product: "postgres", config };
  return sidecar.request("connect", params);
}

/** Only the sidecars started by this test process. */
function kill(): void {
  execFileSync("pkill", ["-9", "-P", String(process.pid), "rowdeo-sidecar"]);
}

test("runs a query, line separators included", async () => {
  const { sidecar, crashes } = start();
  const sessionId = await connect(sidecar);
  const sql = "SELECT U&'a\\2028b' || chr(10) || 'c'";
  await sidecar.request("query", { sessionId, queryId: "q", sql });
  const batch = await sidecar.request<{ rows: string[][] }>("fetch", { queryId: "q", maxRows: 9 });
  assert.deepEqual(batch.rows, [["a\u2028b\nc"]]);
  await sidecar.stop();
  assert.equal(crashes(), 0);
  await assert.rejects(sidecar.request("introspect", {}), { kind: "connection" });
});

test("every database has its logos", async () => {
  const { sidecar } = start();
  const products = await sidecar.products();
  assert.equal(new Set(products.map(({ id }) => id)).size, products.length);
  for (const { id } of products) {
    for (const file of [`${id}.svg`, `${id}-off.svg`]) {
      const svg = readFileSync(new URL(`../media/drivers/${file}`, import.meta.url), "utf8");
      assert.match(svg, /^<svg /, file);
    }
  }
  await sidecar.stop();
});

test("suggests what is in the database", async () => {
  const { sidecar } = start();
  const { sessionId, location } = await open(sidecar);
  assert.deepEqual(location, ["rowdeo", "public"]);
  const product = (await sidecar.products()).find(({ id }) => id === "postgres");
  assert.ok(product);
  const catalog = {
    syntax: product.syntax,
    location,
    children: async (path: string[]) =>
      (await sidecar.request<{ nodes: Node[] }>("introspect", { sessionId, path })).nodes,
  };
  const inserted = async (sql: string): Promise<string[]> =>
    (await complete(sql, sql.length, catalog)).items.map(({ insert }) => insert);
  assert.deepEqual(await inserted("SELECT * FROM types WHERE feeling = "), [
    "'sad'",
    "'ok'",
    "'happy'",
  ]);
  assert.ok((await inserted("SELECT * FROM ")).includes('"Odd ""names""".'));
  await sidecar.stop();
});

test("reads a table", async () => {
  const { sidecar } = start();
  const sessionId = await connect(sidecar);
  const table = {
    path: ["rowdeo", "shop", "orders"],
    filter: "id < 10",
    sort: { column: "id", descending: true },
    limit: 1,
    offset: 1,
  };
  await sidecar.request("table", { sessionId, queryId: "q", table });
  const batch = await sidecar.request<{ rows: string[][] }>("fetch", { queryId: "q", maxRows: 9 });
  assert.equal(batch.rows[0]?.[0], "8");
  table.path = ["rowdeo"];
  const notATable = sidecar.request("table", { sessionId, queryId: "r", table });
  await assert.rejects(notATable, { kind: "unsupported" });
  await sidecar.stop();
});

test("a crash fails the pending requests, then a new process starts", async () => {
  const { sidecar, crashes } = start();
  const sessionId = await connect(sidecar);
  await sidecar.request("query", { sessionId, queryId: "q", sql: "SELECT pg_sleep(60)" });
  const pending = sidecar.request("fetch", { queryId: "q", maxRows: 1 });
  kill();
  await assert.rejects(pending, { kind: "connection" });
  assert.equal(crashes(), 1);
  assert.equal(await connect(sidecar), "1");
  await sidecar.stop();
  assert.equal(crashes(), 1);
});

test("a missing binary is reported, not thrown away", async () => {
  const sidecar = new Sidecar({
    path: "/nonexistent",
    log: () => undefined,
    onCrash: () => assert.fail("it never ran"),
  });
  await assert.rejects(sidecar.request("connect", {}), /could not start/);
  await sidecar.stop();
});

test("the history writes no secret, not even for a moment", async (t) => {
  const logs: string[] = [];
  const sidecar = new Sidecar({ path, log: (text) => logs.push(text), onCrash: () => undefined });
  const folder = await mkdtemp(join(tmpdir(), "rowdeo-"));
  t.after(() => rm(folder, { recursive: true }));
  const history = new History(folder);
  const scripts = {
    postgres: [
      "SELECT 1 AS kept;\nCREATE USER a PASSWORD 'hunter2';\nSELECT 2 -- pwd hunter2",
      "SELECT 'postgres://ada:hunter2@host/db'",
      "hunter2",
    ],
    clickhouse: [
      "SELECT * FROM s3('https://a/b', 'key', 'hunter2')",
      "CREATE TABLE a (b Int8) ENGINE = S3Queue('https://a/b', 'key', 'hunter2')",
    ],
    sqlserver: ["SELECT 1 CREATE LOGIN a WITH PASSWORD = 'hunter2'"],
    mysql: ["CREATE TABLE a (b int) ENGINE=FEDERATED CONNECTION='mysql://ada:hunter2@host/db'"],
    duckdb: ["FROM 'https://a/b.parquet?X-Amz-Signature=hunter2'"],
  };
  // Every file, half written ones included, as it is written.
  const seen: string[] = [];
  const watcher = watch(folder, (_, file) => {
    try {
      seen.push(readFileSync(join(folder, file ?? ""), "utf8"));
    } catch {
      // It has its final name already.
    }
  });
  let at = 0;
  for (const [product, all] of Object.entries(scripts)) {
    for (const sql of all) {
      const kept = await sidecar.request<Remembered>("remember", { product, sql });
      assert.equal(kept.whole, false, sql);
      const result = { ms: 1, end: "done" as const, rows: 0, affected: null };
      await history.add({ connection: "a", at: at++, ...kept, ...result });
    }
  }
  const files = await readdir(folder);
  assert.equal(files.length, at);
  const written = files.map((file) => readFileSync(join(folder, file), "utf8"));
  watcher.close();
  await sidecar.stop();
  assert.doesNotMatch([...written, ...seen, ...logs].join("\n"), /hunter2/);
  assert.match(written.join("\n"), /SELECT 1 AS kept;\\n-- CREATE USER: not kept/);
});
