import assert from "node:assert/strict";
import { execFile } from "node:child_process";
import { mkdtemp, readdir, readFile, rm, stat, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test, type TestContext } from "node:test";
import { promisify } from "node:util";
import { byDay, duration, firstLine, History, outcome, type Ran } from "../src/history.ts";
import { arrange, labelOf, Library } from "../src/library.ts";

const ran = (at: number, more: Partial<Ran> = {}): Ran => ({
  ...{ connection: "a", at, ms: 5, end: "done", rows: 1, affected: null },
  ...{ text: `SELECT ${String(at)}`, whole: true, ...more },
});
async function folder(t: TestContext): Promise<string> {
  const parent = await mkdtemp(join(tmpdir(), "rowdeo-"));
  t.after(() => rm(parent, { recursive: true }));
  return join(parent, "kept");
}
const times = async (history: History): Promise<number[]> =>
  (await history.list()).map(({ at }) => at);

test("the history keeps the last runs, within its limits", async (t) => {
  const path = await folder(t);
  const history = new History(path, 3, 2000);
  assert.deepEqual(await history.list(), []);
  for (const at of [9, 10, 2, 11]) {
    await history.add(ran(at));
  }
  assert.deepEqual(await times(history), [11, 10, 9]);
  const [file = ""] = await readdir(path);
  if (process.platform !== "win32") {
    assert.equal((await stat(join(path, file))).mode & 0o777, 0o600);
    assert.equal((await stat(path)).mode & 0o777, 0o700);
  }
  await history.add(ran(12, { text: "x".repeat(1700) }));
  assert.deepEqual(await times(history), [12, 11]);
  const [, last] = await history.list();
  await history.remove(last?.id ?? "");
  assert.deepEqual(await times(history), [12]);
  await assert.rejects(history.remove("../kept"));
  await history.clear();
  assert.deepEqual(await readdir(path), []);
});

test("what cannot be read is left out, and cleared with the rest", async (t) => {
  const path = await folder(t);
  const history = new History(path);
  await history.add(ran(1));
  await writeFile(join(path, "broken.json"), "{");
  await writeFile(join(path, "later.json"), '{"version":2,"value":{}}');
  await writeFile(join(path, "half.json.0"), "{");
  assert.deepEqual(await times(history), [1]);
  await history.clear();
  assert.deepEqual(await readdir(path), []);
});

test("two processes write at the same time, and nothing comes back", async (t) => {
  const path = await folder(t);
  const url = JSON.stringify(new URL("../src/history.ts", import.meta.url).href);
  const write = (from: number): Promise<unknown> => {
    const script = `const { History } = await import(${url});
      const history = new History(${JSON.stringify(path)});
      for (let at = ${String(from)}; at < ${String(from)} + 40; at++) {
        await history.add({ connection: "a", at, ms: 1, end: "done", rows: 0, affected: null,
          text: "SELECT 1", whole: true });
      }`;
    return promisify(execFile)(process.execPath, ["--input-type=module", "-e", script]);
  };
  await Promise.all([write(100), write(200)]);
  const mine = new History(path);
  assert.equal((await mine.list()).length, 80);
  // One window clears while the other one still shows them, then runs something else.
  const other = new History(path);
  await other.list();
  await mine.clear();
  await other.add(ran(300));
  assert.deepEqual(await times(mine), [300]);
});

test("the history goes with its connection", async (t) => {
  const history = new History(await folder(t));
  await history.add(ran(1));
  await history.add(ran(2, { connection: "b" }));
  await history.add(ran(3, { connection: "c" }));
  await history.forget("a");
  assert.deepEqual(await times(history), [3, 2]);
});

test("words of a run", () => {
  assert.equal(outcome(ran(1, { rows: 1200, ms: 1500 })), "1,200 rows, 1.5 s");
  assert.equal(outcome(ran(1, { rows: null, affected: 3 })), "3 affected, 5 ms");
  assert.equal(outcome(ran(1, { rows: null })), "Done, 5 ms");
  assert.equal(outcome(ran(1, { end: "failed" })), "Failed");
  assert.equal(duration(125_000), "2 min 5 s");
  assert.equal(firstLine("-- a\n/* b */\n SELECT *\n  FROM c"), "SELECT * FROM c");
  assert.equal(firstLine("-- only"), "-- only");
  assert.equal(firstLine("// a\ndb.c.find()"), "db.c.find()");
  const now = new Date(2024, 2, 1, 1).getTime();
  const runs = [0, 2, 30, 24 * 40].map((hours) => ({ at: now - hours * 3_600_000 }));
  assert.deepEqual(
    byDay(runs, now).map(({ label, runs: those }) => [label, those.length]),
    [
      ["Today", 1],
      ["Yesterday", 1],
      ["Feb 28, 2024", 1],
      ["Jan 21, 2024", 1],
    ],
  );
});

test("the library keeps what the user gives it", async (t) => {
  const path = await folder(t);
  const library = new Library(path);
  const query = { type: "query" as const, sql: "SELECT 1", connection: "a" };
  await library.save({ ...query, name: "b 10", folder: "Sales" });
  await library.save({ ...query, name: "b 9", folder: "Sales" });
  await library.save({ ...query, name: "alone", folder: "" });
  await library.save({ type: "draft", sql: "-- x\nSELECT 2", connection: "a", at: 1 });
  const table = { connection: "b", path: ["app", "users"], kind: "table" as const };
  await library.addTable(table);
  await library.addTable(table);
  const shown = async (): Promise<unknown> => {
    const { groups, loose } = arrange(await library.list());
    return [
      ...groups.map(({ label, items }) => [label, ...items.map(labelOf)]),
      loose.map(labelOf),
    ];
  };
  assert.deepEqual(await shown(), [
    ["Sales", "b 9", "b 10"],
    ["Drafts", "SELECT 2"],
    ["Favorite Tables", "users"],
    ["alone"],
  ]);
  // Queries survive their connection, tables do not.
  await library.forget("b");
  const found = await library.find("Sales", "b 9");
  await library.save({ ...query, name: "b 9", folder: "", sql: "SELECT 3" }, found?.id);
  assert.deepEqual(await shown(), [
    ["Sales", "b 10"],
    ["Drafts", "SELECT 2"],
    ["alone", "b 9"],
  ]);
  assert.match(await readFile(join(path, `${found?.id ?? ""}.json`), "utf8"), /SELECT 3/);
});
