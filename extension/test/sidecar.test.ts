// With the real sidecar (`cargo build`) and the PostgreSQL of docker-compose.yml.

import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { fileURLToPath } from "node:url";
import { test } from "node:test";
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

async function connect(sidecar: Sidecar): Promise<string> {
  const config = {
    host: "127.0.0.1",
    port: 55432,
    user: "rowdeo",
    password: "rowdeo_dev",
    database: "rowdeo",
    tls: "disable",
  };
  const params = { driver: "postgres", config };
  return (await sidecar.request<{ sessionId: string }>("connect", params)).sessionId;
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
