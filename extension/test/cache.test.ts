import assert from "node:assert/strict";
import { mkdtemp, readdir, rm, stat, utimes, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { AnswerCache } from "../src/cache.ts";
import type { Kept } from "../src/rdeo.ts";

const answer = (id: string, at = 0, size = 1): Kept => ({
  ...{ id, at, key: id, title: "", index: 0, connection: "A", complete: true, columns: ["a"] },
  rows: [["x".repeat(size)], [null]],
});
const ids = (answers: Kept[]): string[] => answers.map(({ id }) => id);

test("the cache keeps answers, within its limit", async (t) => {
  const parent = await mkdtemp(join(tmpdir(), "rowdeo-"));
  const folder = join(parent, "documents");
  t.after(() => rm(parent, { recursive: true }));
  const cache = new AnswerCache(folder, 4000);

  assert.deepEqual(await cache.load("file:///a.rdeo"), []);
  await cache.save("file:///a.rdeo", [answer("one")]);
  assert.deepEqual(await cache.load("file:///a.rdeo"), [answer("one")]);
  assert.deepEqual(await cache.load("file:///b.rdeo"), []);

  const [file = ""] = await readdir(folder);
  assert.match(file, /^[\da-f]{64}\.json$/);
  if (process.platform !== "win32") {
    assert.equal((await stat(join(folder, file))).mode & 0o777, 0o600);
  }

  // Too much for one document: the oldest answers go.
  await cache.save("file:///a.rdeo", [answer("old", 1, 1500), answer("new", 2, 1500)]);
  assert.deepEqual(ids(await cache.load("file:///a.rdeo")), ["new"]);

  // Too much for all of them: the oldest documents go.
  await utimes(join(folder, file), 1, 1);
  await cache.save("file:///b.rdeo", [answer("b", 3, 1500)]);
  assert.equal((await readdir(folder)).length, 2);
  await cache.save("file:///c.rdeo", [answer("c", 3, 1500)]);
  assert.deepEqual(await cache.load("file:///a.rdeo"), []);
  assert.deepEqual(ids(await cache.load("file:///c.rdeo")), ["c"]);

  // A damaged file is as good as none.
  for (const name of await readdir(folder)) {
    await writeFile(join(folder, name), "{");
  }
  assert.deepEqual(await cache.load("file:///c.rdeo"), []);

  await cache.save("file:///c.rdeo", [answer("c")]);
  await cache.clear("file:///c.rdeo");
  assert.deepEqual(await cache.load("file:///c.rdeo"), []);
  await cache.clearAll();
  await cache.clearAll();
  assert.deepEqual(await readdir(parent), []);
});
