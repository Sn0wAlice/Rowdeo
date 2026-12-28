import assert from "node:assert/strict";
import { test } from "node:test";
import type { Activity, ActivityFigure, ActivitySession } from "../src/messages.ts";
import {
  done,
  figureText,
  grouped,
  lasting,
  linkFacts,
  nounOf,
  question,
  summary,
  waiting,
} from "../webview/watching.ts";

const session = (id: string, given: Partial<ActivitySession> = {}): ActivitySession => ({
  id,
  began: "",
  user: "ada",
  database: "shop",
  application: null,
  client: null,
  state: "idle",
  seconds: null,
  transaction: null,
  waits: null,
  statement: null,
  ends: ["statement", "session"],
  ...given,
});

const activity: Activity = {
  sessions: [
    session("1", { state: "open", seconds: 90, transaction: 125 }),
    session("2", { state: "running", seconds: 5 }),
    session("3", { state: "running", seconds: 1, waits: "Waiting for table metadata lock" }),
    session("4", { state: "running", seconds: 2 }),
    session("5", { state: "running", seconds: 70, waits: "LWLock: WALWrite" }),
  ],
  locks: [
    { waiting: "2", by: ["1", "a prepared transaction"], on: "shop.orders", mode: "X" },
    { waiting: "9", by: ["1"], on: null, mode: null },
  ],
  figures: [],
  replication: null,
  notes: [],
};

test("a time has two units at most", () => {
  assert.deepEqual([0.2, 1, 59.9, 60, 200, 7500, 180_000].map(lasting), [
    "less than 1 s",
    "1 s",
    "59 s",
    "1 min",
    "3 min 20 s",
    "2 h 5 min",
    "2 d 2 h",
  ]);
});

test("who waits comes first, then what runs for longest", () => {
  const groups = grouped(activity).map(([group, all]) => [group, all.map(({ id }) => id)]);
  assert.deepEqual(groups, [
    ["waiting", ["2", "3"]],
    ["running", ["5", "4"]],
    ["open", ["1"]],
  ]);
  assert.deepEqual(summary(activity, "session"), [
    "5 sessions",
    "2 waiting for a lock",
    "2 running",
    "1 with a transaction open",
  ]);
});

test("a lock says who holds it, and a session whom it holds up", () => {
  const said = activity.sessions.map((one) => waiting(one, activity));
  assert.deepEqual(said, [
    ["Holds up 2 others"],
    ["Waits for shop.orders (X), held by 1: ada and a prepared transaction"],
    ["Waits: Waiting for table metadata lock"],
    [],
    ["Waits: LWLock: WALWrite"],
  ]);
});

test("a total becomes a speed at the second reading", () => {
  const total = (value: number): ActivityFigure => ({
    name: "Statements",
    value,
    limit: null,
    unit: "total",
  });
  assert.deepEqual(figureText(total(5000), undefined, 0), { value: "5,000", hint: "in all" });
  const speed = figureText(total(5000), total(4995), 10);
  assert.deepEqual(speed, { value: "0.5/s", hint: "5,000 in all" });
  // The server started again.
  assert.equal(figureText(total(5), total(5000), 10).value, "5");
  const count: ActivityFigure = { ...total(3), unit: "count", limit: 100 };
  assert.deepEqual(figureText(count, count, 10), { value: "3", hint: "of 100" });
});

test("a link says how late it is", () => {
  const link = { name: "a", state: "streaming", seconds: 0.2, bytes: 0, problem: null };
  assert.equal(linkFacts(link), "streaming · up to date");
  assert.equal(
    linkFacts({ ...link, seconds: 65, bytes: 2048 }),
    "streaming · 1 min 5 s late · 2.0 KB behind",
  );
});

test("the question names the session, the connection and what is lost, then the SQL", () => {
  const review = {
    session: session("7", { state: "running", seconds: 3, statement: "x".repeat(500) }),
    sql: "SELECT pg_terminate_backend(7)",
    notes: ["A note."],
    seen: null,
  };
  const at = { connection: "Shop", noun: "session" };
  const { message, detail, button } = question(review, "session", at);
  assert.equal(message, "End the session 7?");
  assert.equal(button, "End Session");
  assert.match(detail, /^Connection: Shop\nWho: ada on shop\nNow: Running for 3 s\n/);
  assert.match(detail, /x{400}…/);
  assert.match(detail, /transaction is undone\. This cannot be undone\.\n\nA note\./);
  assert.ok(detail.endsWith("\n\nSELECT pg_terminate_backend(7)"));
  const stop = question(review, "statement", at);
  assert.equal(stop.message, "Stop what the session 7 runs?");
  assert.equal(stop.button, "Stop Statement");
  const query = question(review, "statement", { ...at, noun: nounOf("sql", ["statement"]) });
  assert.equal(query.message, "Stop the query 7?");
  assert.equal(query.button, "Stop Query");
  assert.equal(
    done("statement", "7", "session", "Shop"),
    "Asked Shop to stop the statement of session 7.",
  );
});
