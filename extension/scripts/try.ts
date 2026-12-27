// Starts a packaged sidecar and reads a file with it: `node scripts/try.ts <sidecar>`. DuckDB is
// the part that is linked differently in a package, so this checks it with all its extensions.

import assert from "node:assert/strict";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { Sidecar } from "../src/sidecar.ts";

const path = process.argv[2];
assert.ok(path, "Which sidecar?");
const folder = mkdtempSync(join(tmpdir(), "rowdeo-"));
const file = join(folder, "numbers.csv");
writeFileSync(file, "n\n1\n2\n");

let crashed = false;
const sidecar = new Sidecar({
  path,
  log: (text) => process.stderr.write(text),
  onCrash: () => {
    crashed = true;
  },
});
try {
  const { sessionId } = await sidecar.request<{ sessionId: string }>("connect", {
    product: "csv",
    // Nothing can hold DuckDB to reading a CSV file: Rowdeo asks to say so.
    config: { file, readOnly: false },
  });
  const sql = `SELECT (SELECT sum(n) FROM '${file.replaceAll("'", "''")}'),
    (SELECT string_agg(extension_name, ' ' ORDER BY extension_name) FROM duckdb_extensions() WHERE loaded),
    json_extract('{"a": 3}', '$.a'),
    timezone('Europe/Paris', TIMESTAMPTZ '2026-01-01 00:00:00+00')`;
  await sidecar.request("query", { sessionId, queryId: "q", sql });
  const { rows } = await sidecar.request<{ rows: string[][] }>("fetch", {
    queryId: "q",
    maxRows: 9,
  });
  console.log(rows);
  assert.deepEqual(rows, [["3", "core_functions icu json parquet", "3", "2026-01-01 01:00:00"]]);
} finally {
  await sidecar.stop();
  rmSync(folder, { recursive: true, force: true });
}
assert.equal(crashed, false);
