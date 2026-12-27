import assert from "node:assert/strict";
import { test } from "node:test";
import {
  cellsWith,
  search,
  summary,
  type Ask,
  type Found,
  type Left,
  type Progress,
} from "../src/search.ts";
import { SidecarError } from "../src/sidecar.ts";

const TREE: Record<string, [string, string][]> = {
  "": [
    ["schema", "shop"],
    ["schema", "secret"],
  ],
  shop: [
    ["view", "ada_view"],
    ["table", "people"],
    ["table", "slow"],
    ["table", "broken"],
    ["table", "photos"],
  ],
};

/** A server where `slow` never answers, until it is cancelled. */
function server(): { ask: Ask; calls: string[]; waiting: Promise<void> } {
  const calls: string[] = [];
  const tables = new Map<string, string>();
  let cancelled: (() => void) | undefined;
  let started = (): void => undefined;
  const waiting = new Promise<void>((resolve) => (started = resolve));
  const answer = (method: string, params: Record<string, unknown>): unknown => {
    const path = (params["path"] as string[] | undefined)?.join(".") ?? "";
    const id = String(params["queryId"]);
    const table = tables.get(id) ?? path.replace("shop.", "");
    calls.push(`${method} ${table}`);
    switch (method) {
      case "introspect": {
        const nodes = TREE[path];
        if (!nodes) {
          throw new SidecarError("server", "not for you");
        }
        return { nodes: nodes.map(([kind, name]) => ({ kind, name, detail: null })) };
      }
      case "search":
        return table === "photos"
          ? { columns: ["photo"], filter: null, unread: ["photo"] }
          : { columns: ["id", "ada"], filter: `in ${table}`, unread: [] };
      case "table":
        tables.set(id, (params["table"] as { path: string[] }).path.at(-1) ?? "");
        return null;
      case "cancel":
        cancelled?.();
        return null;
      default:
        break;
    }
    if (table === "broken") {
      throw new SidecarError("server", "it broke");
    }
    if (table === "slow") {
      started();
      return new Promise((_, reject) => {
        cancelled = () => {
          reject(new SidecarError("cancelled", "query cancelled"));
        };
      });
    }
    const rows = table === "people" ? Array.from({ length: 21 }, (_, i) => [String(i), "Ada"]) : [];
    const columns = ["id", "ada"].map((name) => ({ name, typeName: "text" }));
    return { columns, rows, done: true };
  };
  const ask = (method: string, params: object): Promise<unknown> =>
    Promise.resolve().then(() => answer(method, params as Record<string, unknown>));
  return { ask: ask as Ask, calls, waiting };
}

function collect(): {
  report: Parameters<typeof search>[3];
  found: Found[];
  left: Left[];
  last: () => Progress;
} {
  const found: Found[] = [];
  const left: Left[] = [];
  let last: Progress = { listing: true, tables: 0, done: 0, unread: 0 };
  return {
    report: {
      progress: (progress) => (last = progress),
      found: (table) => found.push(table),
      left: (table) => left.push(table),
    },
    found,
    left,
    last: () => last,
  };
}

test("a search reads the tables, says what it left, and stops on the server", async () => {
  const { ask, calls, waiting } = server();
  const { report, found, left, last } = collect();
  const stop = new AbortController();
  const searching = search(ask, { text: "ADA", path: [], values: true }, stop.signal, report);
  await waiting;
  // The other tables are read meanwhile.
  await new Promise((resolve) => setTimeout(resolve, 20));
  assert.deepEqual(last(), { listing: false, tables: 5, done: 4, unread: 1 });
  stop.abort();
  await searching;
  assert.ok(calls.includes("cancel slow"));
  // Views come last.
  assert.equal(calls.filter((call) => call.startsWith("search ")).at(-1), "search ada_view");

  const byName = new Map(found.map((table) => [table.path.at(-1), table]));
  assert.deepEqual([...byName.keys()].sort(), ["ada_view", "broken", "people"]);
  const people = byName.get("people");
  assert.equal(people?.rows, 20);
  assert.equal(people.more, true);
  assert.equal(people.cells.length, 20);
  assert.equal(people.filter, "in people");
  assert.deepEqual(people.columns, ["ada"]);
  assert.equal(byName.get("ada_view")?.named, true);
  assert.equal(byName.get("ada_view")?.filter, null);
  assert.deepEqual(
    left.map(({ path, reason, filter }) => [path.join("."), reason, filter]),
    [
      ["secret", "not for you", null],
      ["shop.broken", "it broke", "in broken"],
    ],
  );
});

test("names only: no table is read", async () => {
  const { ask, calls } = server();
  const { report, found, last } = collect();
  const { signal } = new AbortController();
  await search(ask, { text: "photo", path: ["shop"], values: false }, signal, report);
  assert.ok(!calls.some((call) => call.startsWith("table") || call.startsWith("fetch")));
  assert.deepEqual(
    found.map(({ path, named, columns }) => [path.join("."), named, columns]),
    [["shop.photos", true, ["photo"]]],
  );
  assert.equal(last().unread, 0);
});

test("a lost connection ends the search", async () => {
  const { ask } = server();
  const lost: Ask = (method, params) =>
    method === "search"
      ? Promise.reject(new SidecarError("connection", "gone"))
      : ask(method, params);
  const { report, left } = collect();
  const { signal } = new AbortController();
  const searching = search(lost, { text: "a", path: ["shop"], values: true }, signal, report);
  await assert.rejects(searching, { message: "gone" });
  assert.deepEqual(left, []);
});

test("a value is cut around what was found", () => {
  const cells = (value: string | null, text: string): string[] =>
    cellsWith([{ name: "c", typeName: "text" }], [value], text).map((cell) => {
      const [from, to] = cell.match;
      return `${cell.text.slice(0, from)}[${cell.text.slice(from, to)}]${cell.text.slice(to)}`;
    });
  assert.deepEqual(cells("Ada\n  Lovelace", "love"), ["Ada [Love]lace"]);
  assert.deepEqual(cells(null, "a"), []);
  assert.deepEqual(cells("Bob", "a"), []);
  // This letter gets longer in lower case.
  assert.deepEqual(cells("İİ ada", "ada"), []);
  const [long = ""] = cells(`${"x".repeat(500)}ada${"y".repeat(500)}`, "ada");
  assert.match(long, /^…x{10}\[ada\]y+…$/);
  assert.ok(long.length < 130);
});

test("the summary says what was read and what was not", () => {
  const progress = { listing: false, tables: 1200, done: 7, unread: 2 };
  const counts = { found: 1, left: 1, values: true };
  assert.equal(
    summary(progress, "running", counts),
    "Searching: 7 of 1,200 tables, found in 1 table…",
  );
  assert.equal(
    summary(progress, "done", counts),
    "1,200 tables searched, found in 1 table. 1 not read in full: see the end of the list. 2 columns left out: binary, nested, true or false, or of the server itself.",
  );
  assert.equal(
    summary({ ...progress, unread: 0 }, "stopped", { ...counts, found: 0, left: 0 }),
    "Stopped. 7 of 1,200 tables searched, nothing found.",
  );
  const none = { listing: true, tables: 0, done: 0, unread: 0 };
  assert.equal(summary(none, new Error("refused"), counts), "The search could not start: refused");
});
