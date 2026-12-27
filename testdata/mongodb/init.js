// Test data. `ready` comes last: the healthcheck waits for it.
const demo = db.getSiblingDB("demo");

db.getSiblingDB("admin").createUser({
  user: "reader",
  pwd: "rowdeo_dev",
  roles: [{ role: "read", db: "demo" }],
});
// Its account is in its own database, not in `admin`.
demo.createUser({ user: "local", pwd: "rowdeo_dev", roles: ["read"] });

// The rows of `CONTRACT` in rowdeo-testkit.
demo.contract.insertMany([
  { _id: Long("1"), name: "Ada" },
  { _id: Long("2"), name: null },
  { _id: Long("9007199254740993"), name: "<b>é🦀</b> 'q' \"d\" \\ ` ;--" },
]);

const cities = ["Paris", "Lyon", "Nantes", "Lille"];
const states = ["paid", "sent", "new", "cancelled"];
demo.orders.insertMany(
  Array.from({ length: 5000 }, (_, i) => ({
    _id: i + 1,
    customer: { name: `Customer ${i % 700}`, city: cities[i % 4] },
    status: states[(i * 7) % 4],
    amount: Decimal128((((i * 7919) % 100000) / 100).toFixed(2)),
    items: [{ sku: `S${i % 50}`, count: (i % 5) + 1 }],
    at: new Date(Date.UTC(2025, 0, 1) + i * 3600_000),
    ...(i % 8 === 0 && { note: "Call before delivery" }),
  })),
);

demo.types.insertOne({
  _id: ObjectId("65a000000000000000000001"),
  int: 7,
  long: Long("9223372036854775807"),
  double: 0.1,
  whole: Double(7),
  large: 1e300,
  nan: NaN,
  infinite: -Infinity,
  zero: Double(-0),
  decimal: Decimal128("1.10"),
  digits: Decimal128("9.999999999999999999999999999999999E+6144"),
  text: "é🦀\n\"q\"",
  empty: "",
  yes: true,
  nothing: null,
  date: ISODate("2024-02-29T12:34:56.123Z"),
  second: ISODate("1950-01-01T00:00:00Z"),
  far: new Date(8640000000000000),
  binary: BinData(0, "AP8="),
  uuid: UUID("00112233-4455-6677-8899-aabbccddeeff"),
  timestamp: Timestamp({ t: 5, i: 6 }),
  regex: /^a"b/i,
  smallest: MinKey(),
  list: [1, Long("2"), 7.5, "a", null, { b: Double(2) }],
  nested: { a: { "b.c": Decimal128("1.0") } },
  "dot.ted": 1,
  $dollar: 2,
});

// Fields and types that change from one document to the next. The last ones come after the first
// thousand, which decide the columns.
demo.mixed.insertMany([
  { _id: 1, v: 1, n: 1 },
  { _id: 2, v: "1", n: 2.5 },
  { _id: 3, v: [1], n: Decimal128("3.10") },
  ...Array.from({ length: 1500 }, (_, i) => ({ _id: i + 4, n: i })),
  { _id: 2000, late: "é", n: Long("5") },
  { _id: 2001, n: "text" },
]);

// Links that only the names and the types suggest.
const ada = ObjectId("65a0000000000000000000a1");
const alan = ObjectId("65a0000000000000000000a2");
demo.authors.insertMany([
  { _id: ada, name: "Ada", countryId: 1 },
  { _id: alan, name: "Alan", countryId: 2 },
]);
demo.countries.insertMany([
  { _id: 1, name: "France" },
  { _id: Long("2"), name: "Peru" },
]);
demo.books.insertMany([
  { _id: "b1", author: ada, tags: ["red", "Blue"], publisher_id: "p" },
  { _id: "b2", author: ada, tags: [], publisher_id: 1 },
  { _id: "b3", author: alan },
]);
demo.reviews.insertOne({ _id: UUID("00112233-4455-6677-8899-aabbccddeeff"), book_id: "b1" });

demo.createCollection("checked", {
  validator: { $jsonSchema: { required: ["name"], properties: { name: { bsonType: "string" } } } },
  validationLevel: "moderate",
});
demo.checked.createIndex({ name: 1, at: -1 }, { unique: true, name: "by name" });
demo.checked.createIndex({ note: "text" });

demo.createCollection("empty");
demo.createView("paid", "orders", [{ $match: { status: "paid" } }]);
demo.createView("recent", "orders", [
  { $match: { at: { $gte: ISODate("2025-01-02") }, status: { $not: /^CAN/i } } },
]);
demo.createCollection("metrics", { timeseries: { timeField: "at", metaField: "host" } });
demo.metrics.insertMany([
  { at: ISODate("2025-01-01T00:00:00Z"), host: "a", load: 0.5 },
  { at: ISODate("2025-01-01T00:01:00Z"), host: "b", load: 1 },
]);
demo.getCollection('odd "name".x').insertOne({ _id: 1, "Été": true });
// What the tests write in, besides the collections that they make.
demo.createCollection("series", { timeseries: { timeField: "at", metaField: "host" } });
demo.createCollection("imports", { timeseries: { timeField: "at", metaField: "host" } });
demo.createCollection("capped", { capped: true, size: 4096 });
demo.capped.insertOne({ _id: 1, x: 1 });
demo.createCollection("folded", { collation: { locale: "en", strength: 2 } });
// Too many documents to read them all, here and through a view.
demo.orders.aggregate([
  { $project: { _id: 0, status: 1, n: { $range: [0, 60] }, o: "$_id" } },
  { $unwind: "$n" },
  { $set: { n: { $add: ["$n", { $multiply: ["$o", 60] }] } } },
  { $out: "many" },
]);
demo.createView("every", "many", [{ $match: {} }]);
// More fields than Explore has cards for. `_id` and `f0` are in both.
const wide = (_id, count) =>
  Object.fromEntries([["_id", _id], ...Array.from({ length: count }, (_, i) => [`f${i}`, i])]);
demo.wide.insertMany([wide(1, 250), wide(2, 199)]);
// Types and fields that vary, numbers of all kinds and names that no filter can write.
demo.varied.insertMany([
  { _id: 1, s: "", n: 1, d: ISODate("2024-01-01"), l: [], "a.b": 1, m: 1, w: 0.1 },
  { _id: 2, s: "a", n: Double(1), d: ISODate("2024-03-01"), l: ["a"], $c: "x", m: "1", w: 0.3 },
  { _id: 3, s: null, n: Long("3"), d: null, l: null, m: null, w: 0.5 },
  { _id: 4, s: "a", n: Decimal128("40.5"), l: {}, m: true, w: NaN },
  { _id: 5, n: Double(-7), d: ISODate("2024-06-30T12:00:00.5Z"), l: "", w: 1 },
]);
demo.ready.insertOne({ _id: 1 });
