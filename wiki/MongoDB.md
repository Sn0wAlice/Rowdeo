# MongoDB

| | |
| --- | --- |
| Works with | MongoDB 7.0, 8.0 and 9.0, and Percona Server for MongoDB 9.0 |
| Port | 27017, with or without TLS |
| Edit documents | not yet |
| Read-only | enforced by the server, [because Rowdeo asks for it with each command](#read-only) |

Other databases that speak the protocol of MongoDB, such as FerretDB, are not supported: they ignore what keeps a connection read-only, so Rowdeo refuses to open one as such.

## Connecting

- **Host** is the address of one server. Addresses that start with `mongodb+srv://`, which MongoDB Atlas gives, are not read yet, nor are lists of several servers.
- **Database** is what `db` stands for in your queries. Left empty, it is `test`, as in the MongoDB shell.
- **User** can stay empty on a server without accounts. Rowdeo looks for the account in the `admin` database, then in the one of the connection.
- Passwords are checked with SCRAM-SHA-256. An account that only has SCRAM-SHA-1, a certificate, LDAP or Kerberos cannot connect yet.
- On a secondary server, Rowdeo accepts to read data that may be a moment behind.

## Read-only

MongoDB has no read-only session. Rowdeo asks the server for one command at a time, in a way that it only accepts for reading:

- each command says `readConcern: majority`, which the server refuses on everything that writes;
- each `aggregate` ends with one more stage that does nothing. The server only accepts `$out` and `$merge` at the very end, so it refuses them.

This holds even for an administrator, and Rowdeo checks at each connection that the server does refuse. If it does not, the connection is not opened.

It has a price: some stages refuse this way of reading, such as `$currentOp`. Use a read-write connection for them.

For more safety, use an account that only has the `read` role:

```js
db.createUser({ user: "reader", pwd: passwordPrompt(), roles: [{ role: "read", db: "shop" }] })
```

`$where` and `$function` run JavaScript on the server. It cannot write, but it can be slow: **Cancel** stops it.

On a read-write connection, an `aggregate` that ends with `$out` or `$merge` writes, and `$out` replaces the whole collection.

## Documents as rows

Each document is a row, and each field of its first level a column, with `_id` first.

- **Objects and arrays** stay in one cell, as JSON that keeps the types: `7` is an int, `7.0` a double, `{"$numberLong":"7"}` a long. The [row panel](Row-Panel) indents them, and you can paste them in a query as they are.
- **A field that changes type** gives a column of type `mixed`, with every value as JSON: `"1"` is a text and `1` a number. Different types of numbers give a column of type `number`.
- **A missing field and a `null` both show as `NULL`.** To tell them apart, filter with `{ note: { $exists: false } }`.
- **Dates** are in UTC.
- **`(other fields)`**: the columns come from the first thousand documents. When there are more, this last column holds, as JSON, the fields that nobody had seen, and the values that do not have the type of their column. A page of the table tab has at most a thousand documents, so it rarely needs one.

In the tree, the fields of a collection are those of its first 100 documents, since nothing declares them. `in 13 of the 100 read` says that the others do not have that field.

## The table tab

The filter is an object, as in `find`:

```js
{ status: "paid", amount: { $gt: 100 }, at: { $gte: ISODate("2025-01-01") } }
```

Click a header to sort. A field whose name has a dot or starts with `$` cannot be sorted. On a view or a time series without a sort, documents may be repeated or missed from one page to the next.

## Queries

**New Query** on a MongoDB connection opens a file written as in the MongoDB shell. Saved with the `.mongo` extension, it opens the same way the next time.

```js
// Statements end with ; or with the line.
db.orders.find({ status: "paid" }, { customer: 1, amount: 1 }).sort({ at: -1 }).limit(50)

db.orders.aggregate([
  { $group: { _id: "$status", total: { $sum: "$amount" } } },
  { $sort: { total: -1 } },
])
```

| What | Which |
| --- | --- |
| On a collection | `find`, `findOne`, `aggregate`, `countDocuments`, `estimatedDocumentCount`, `distinct` |
| After `find` | `sort`, `limit`, `skip`, `projection`, `hint`, `collation`, `min`, `max`, `maxTimeMS`, `comment`, `allowDiskUse`, `count` |
| The plan of a query | `.explain()` or `.explain("executionStats")` at its end |
| Another collection or database | `db.getCollection("odd name")`, `db["odd name"]`, `db.getSiblingDB("other").orders` |
| Values | `ObjectId`, `ISODate`, `new Date`, `NumberInt`, `NumberLong`, `NumberDecimal`, `Double`, `UUID`, `BinData`, `Timestamp`, `RegExp`, `/text/i`, `MinKey`, `MaxKey`, and extended JSON such as `{ "$oid": "…" }` |

It is not JavaScript: there are no variables, functions, loops or calculations, and commands that write do not run. A date without a time zone is in UTC, and an integer too large for an int is a long, where the shell would round it beyond 2<sup>53</sup>.

## What else works

- [Export](Export-Rows) and [copy](Copy-Rows), except as SQL.
- [Compare](Compare-Tables), without writing the differences, and [join or stack](Join-or-Stack), also with other databases.
- [Charts](Charts), [pivot tables](Pivot-Tables) and [documents](Documents).

The [history](History-and-Library) says that a query ran, but does not keep its text yet: Rowdeo cannot tell there whether it holds a secret. For the same reason, it asks before it saves a query to the library.

Not yet: editing, importing, Explore, Search, filters by column, relations and suggestions in the editor.
