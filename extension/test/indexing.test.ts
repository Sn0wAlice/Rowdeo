import assert from "node:assert/strict";
import { test } from "node:test";
import type { IndexCounters, IndexFinding } from "../src/messages.ts";
import { fixOf, listed, proof, sizeOf, worth } from "../webview/indexing.ts";

const known: IndexCounters = { type: "known", since: "2026-01-01 00:00:00 UTC", notes: ["Note."] };
const finding = (own: Partial<IndexFinding>): IndexFinding => ({
  why: { type: "unused" },
  path: ["d", "t"],
  name: "x",
  columns: ["a"],
  size: null,
  uses: null,
  since: null,
  last: null,
  ...own,
});

test("a proof says what was seen, and since when", () => {
  assert.equal(
    proof(finding({ uses: 0, size: 1536 }), known),
    "(a) · never read since 2026-01-01 00:00:00 UTC · 1.5 KB",
  );
  assert.equal(
    proof(finding({ uses: 0, since: "Monday" }), known),
    "(a) · never read since Monday",
  );
  const undated: IndexCounters = { ...known, since: null };
  assert.equal(proof(finding({ uses: 0 }), undated), "(a) · never read");
  const repeats = { type: "repeats" as const, other: "y", columns: ["a", "b"] };
  assert.equal(
    proof(finding({ why: repeats, uses: 1, last: "Friday" }), undated),
    "(a) is how “y” begins: (a, b) · read 1 time · last on Friday",
  );
  const same = { ...repeats, columns: ["a"] };
  assert.equal(proof(finding({ why: same }), undated), "(a) is also what “y” has");
});

test("the counters say what they are worth", () => {
  assert.equal(worth(known, 0), "Counted since 2026-01-01 00:00:00 UTC. Note.");
  assert.equal(
    worth({ ...known, since: null, notes: [] }, 2),
    "2 indexes without a counter: not judged here.",
  );
});

test("each finding keeps its place, and has its own change", () => {
  const key = finding({ why: { type: "key", index: "t_a_idx" }, name: "" });
  assert.deepEqual(listed([finding({}), key], "key"), [[1, key]]);
  assert.deepEqual(fixOf(key), { type: "add", name: "t_a_idx", columns: ["a"] });
  assert.deepEqual(fixOf(finding({})), { type: "drop", name: "x" });
});

test("sizes are short", () => {
  assert.deepEqual([0, 1023, 1024, 10 * 1024 * 1024].map(sizeOf), [
    "0 B",
    "1023 B",
    "1.0 KB",
    "10 MB",
  ]);
});
