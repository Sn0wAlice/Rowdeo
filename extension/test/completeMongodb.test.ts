import assert from "node:assert/strict";
import { test } from "node:test";
import type { Catalog } from "../src/complete.ts";
import { completeMongodb, defineMongodb } from "../src/completeMongodb.ts";
import type { Node } from "../src/messages.ts";

const node = (kind: Node["kind"], name: string, detail: string | null = null): Node => ({
  kind,
  name,
  detail,
});
const TREE: Record<string, Node[]> = {
  "": [node("database", "shop"), node("database", "old")],
  shop: [
    node("table", "orders"),
    node("view", "paid"),
    node("table", "odd 'name'"),
    node("table", "logs.web"),
  ],
  "shop/orders": [node("column", "_id", "int"), node("column", "sent at", "date")],
  "shop/logs.web": [node("column", "line", "string")],
  old: [node("table", "archive")],
  "old/archive": [node("column", "year", "int")],
};
const catalog: Catalog = {
  syntax: {
    language: "mongodb",
    quote: '"',
    foldsCase: false,
    backslashEscapes: false,
    hashComments: false,
  },
  location: ["shop"],
  children: (path) => Promise.resolve(TREE[path.join("/")] ?? []),
};

/** `|` is the cursor. The text once each suggestion is accepted. */
async function accepted(marked: string): Promise<string[]> {
  const at = marked.indexOf("|");
  const text = marked.replace("|", "");
  const { start, end, items } = await completeMongodb(text, at, catalog);
  return items.map(({ insert }) => text.slice(0, start) + insert + text.slice(end));
}

async function has(marked: string, expected: string[], missing: string[] = []): Promise<void> {
  const found = await accepted(marked);
  for (const text of expected) {
    assert.ok(found.includes(text), `${marked}: no ${text} in ${found.join(" ; ")}`);
  }
  for (const text of missing) {
    assert.ok(!found.includes(text), `${marked}: ${text}`);
  }
}

test("collections and what runs on them", async () => {
  assert.deepEqual(await accepted("d|"), ["db."]);
  assert.deepEqual(await accepted("db.a.find(); |"), ["db.a.find(); db."]);
  await has("db.|", [
    "db.orders",
    "db.paid",
    "db.getCollection(\"odd 'name'\")",
    "db.logs.web",
    "db.getSiblingDB(",
  ]);
  await has("db.orders.find()\ndb.or|", ["db.orders.find()\ndb.orders"]);
  await has("db.orders.|", ["db.orders.find(", "db.orders.aggregate("], ["db.orders.sort("]);
  await has("db.logs.|", ["db.logs.web", "db.logs.find("]);
  await has("db.orders.find({}).|", ["db.orders.find({}).sort("], ["db.orders.find({}).find("]);
  await has("db.orders.find({}).sort({ a: 1 }).l|", ["db.orders.find({}).sort({ a: 1 }).limit("]);
  await has("db.getCollection('|')", [
    "db.getCollection('orders')",
    String.raw`db.getCollection('odd \'name\'')`,
  ]);
  await has('db["|', ['db["paid"']);
  await has("db.getSiblingDB('|", ["db.getSiblingDB('old'"]);
  await has("db.getSiblingDB('old').|", ["db.getSiblingDB('old').archive"]);
});

test("fields, tests and values of a filter", async () => {
  await has(
    "db.orders.find({ | })",
    ["db.orders.find({ _id })", 'db.orders.find({ "sent at" })', "db.orders.find({ $or })"],
    ["db.orders.find({ $gt })", "db.orders.find({ $match })"],
  );
  await has("db.orders.find({ a: 1, '|' })", ["db.orders.find({ a: 1, 'sent at' })"]);
  await has("db.orders.find({ $or: [{ | }] })", ["db.orders.find({ $or: [{ _id }] })"]);
  await has(
    "db.orders.find({ _id: { $g| } })",
    ["db.orders.find({ _id: { $gte } })"],
    ["db.orders.find({ _id: { _id } })"],
  );
  await has("db.orders.find({ _id: Ob| })", ["db.orders.find({ _id: ObjectId })"]);
  await has("db.orders.find({}, { | })", ["db.orders.find({}, { _id })"]);
  await has("db.orders.find().sort({ | })", ["db.orders.find().sort({ _id })"]);
  await has("db.orders.distinct('|')", ["db.orders.distinct('_id')"]);
  await has('db["logs.web"].find({ | })', ['db["logs.web"].find({ line })']);
  await has("db.logs.web.find({ | })", ["db.logs.web.find({ line })"]);
  await has("db.getSiblingDB('old').archive.find({ | })", [
    "db.getSiblingDB('old').archive.find({ year })",
  ]);
});

test("stages and expressions of a pipeline", async () => {
  await has("db.orders.aggregate([{ $m| }])", ["db.orders.aggregate([{ $match }])"]);
  await has("db.orders.aggregate([{ $match: { | } }])", [
    "db.orders.aggregate([{ $match: { _id } }])",
  ]);
  await has("db.orders.aggregate([{ $match: { a: 1 } }, { | }])", [
    "db.orders.aggregate([{ $match: { a: 1 } }, { $group }])",
  ]);
  await has("db.orders.aggregate([{ $group: { _id: '$|' } }])", [
    "db.orders.aggregate([{ $group: { _id: '$_id' } }])",
  ]);
  await has("db.orders.aggregate([{ $group: { n: { $s| } } }])", [
    "db.orders.aggregate([{ $group: { n: { $sum } } }])",
  ]);
  await has("db.orders.aggregate([{ $lookup: { | } }])", [
    "db.orders.aggregate([{ $lookup: { foreignField } }])",
  ]);
  await has("db.orders.aggregate([{ $lookup: { from: '|' } }])", [
    "db.orders.aggregate([{ $lookup: { from: 'paid' } }])",
  ]);
});

test("nothing where nothing can be known", async () => {
  for (const text of [
    "// db.|",
    "db.orders.find()|",
    "db.orders.find({ a: 'x|' })",
    "db.orders.find({ a: 12| })",
    "db.orders.find({ a: /x|/ })",
    "db.nowhere.find().sort({ | })",
  ]) {
    assert.deepEqual(await accepted(text), [], text);
  }
  // A quote just opened does not swallow what follows.
  await has("db['|.find({ a: 'b' })", ["db['orders'.find({ a: 'b' })"]);
});

test("where a collection is named", async () => {
  const path = async (marked: string): Promise<string[] | undefined> => {
    const at = marked.indexOf("|");
    return (await defineMongodb(marked.replace("|", ""), at, catalog))?.path;
  };
  assert.deepEqual(await path("db.ord|ers.find()"), ["shop", "orders"]);
  assert.deepEqual(await path("db.lo|gs.web.find()"), ["shop", "logs.web"]);
  assert.deepEqual(await path("db.logs.w|eb.find()"), ["shop", "logs.web"]);
  assert.deepEqual(await path("db.getCollection('pa|id').find()"), ["shop", "paid"]);
  assert.deepEqual(await path("db.getSiblingDB('old').arch|ive.find()"), ["old", "archive"]);
  assert.deepEqual(await path("db.orders.aggregate([{ $lookup: { from: 'pa|id' } }])"), [
    "shop",
    "paid",
  ]);
  for (const text of [
    "db.orders.fi|nd()",
    "db.getSiblingDB('ol|d').archive.find()",
    "db.orders.find({ orders: 'pa|id' })",
    "d|b.orders.find()",
    "db.nowh|ere.find()",
  ]) {
    assert.equal(await path(text), undefined, text);
  }
});

test("statements that write", async () => {
  await has("db.orders.|", ["db.orders.insertOne(", "db.orders.deleteMany("]);
  await has("db.orders.explain().|", [], ["db.orders.explain().deleteOne("]);
  assert.deepEqual(await accepted("db.orders.deleteOne({}).|"), []);
  await has("db.orders.insertOne({ |", ["db.orders.insertOne({ _id"]);
  await has("db.orders.insertMany([{ |", ["db.orders.insertMany([{ _id"]);
  await has("db.orders.deleteMany({ |", [
    "db.orders.deleteMany({ _id",
    "db.orders.deleteMany({ $or",
  ]);
  await has(
    "db.orders.updateOne({ |",
    ["db.orders.updateOne({ _id"],
    ["db.orders.updateOne({ $set"],
  );
  await has("db.orders.updateOne({}, { |", ["db.orders.updateOne({}, { $set"]);
  await has("db.orders.updateOne({}, { $set: { |", ["db.orders.updateOne({}, { $set: { _id"]);
  await has("db.orders.replaceOne({}, { |", ["db.orders.replaceOne({}, { _id"]);
  await has("db.orders.find({}).sort({ |", ["db.orders.find({}).sort({ _id"]);
});
