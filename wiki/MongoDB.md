# MongoDB

| | |
| --- | --- |
| Works with | MongoDB 7.0, 8.0 and 9.0, and Percona Server for MongoDB 9.0 |
| Port | 27017, with or without TLS |
| Edit documents | [add, change and delete](#editing) |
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

- each command says `readConcern: majority`, which the server refuses on everything that writes: `insert`, `update` and `delete` of every kind;
- each `aggregate` ends with one more stage that does nothing. The server only accepts `$out` and `$merge` at the very end, so it refuses them.

Inside a transaction, the server would accept this on a write. So Rowdeo never sends a transaction on a read-only connection.

This holds even for an administrator, and Rowdeo checks at each connection that the server does refuse. If it does not, the connection is not opened.

It has a price: some stages refuse this way of reading, such as `$currentOp`. Use a read-write connection for them.

For more safety, use an account that only has the `read` role:

```js
db.createUser({ user: "reader", pwd: passwordPrompt(), roles: [{ role: "read", db: "shop" }] })
```

`$where` and `$function` run JavaScript on the server. It cannot write, but it can be slow: **Cancel** stops it.

On a read-write connection, all of these write. Rowdeo [asks first](#statements-that-write) for the widest ones.

## Documents as rows

Each document is a row, and each field of its first level a column, with `_id` first.

- **Objects and arrays** stay in one cell, as JSON that keeps the types: `7` is an int, `7.0` a double, `{"$numberLong":"7"}` a long. The [row panel](Row-Panel) indents them, and you can paste them in a query as they are.
- **A field that changes type** gives a column of type `mixed`, with every value as JSON: `"1"` is a text and `1` a number. Different types of numbers give a column of type `number`.
- **A field that a document does not have shows as *missing*,** in the table tab and in the results of a query. `NULL` is a `null` that is really there, and an empty cell an empty text. Copies, exports, charts, pivot tables and [documents](Documents) have nothing else than `NULL` for a missing field, and count both together.
- **Dates** are in UTC.
- **`(other fields)`**: the columns come from the first thousand documents. When there are more, this last column holds, as JSON, the fields that nobody had seen, and the values that do not have the type of their column. In the table tab, it is there as soon as a collection has more rows than the first page.

In the tree, the fields of a collection are those of its first 100 documents, since nothing declares them. `in 13 of the 100 read` says that the others do not have that field.

## The table tab

The filter is an object, as in `find`:

```js
{ status: "paid", amount: { $gt: 100 }, at: { $gte: ISODate("2025-01-01") } }
```

The [funnels of the columns](Filters) write it for you, with values of the right type. Next to what you wrote, they give `{ $and: [yours, theirs] }`, so yours keeps its meaning. They come from the first 100 documents: a field that only shows up later has no funnel, but you can write its filter.

- **Is NULL** finds the documents where the field is missing or `null`. For the missing ones alone, write `{ note: { $exists: false } }`.
- **Is**, in a column of lists, also finds one of their values: `red` finds `["red","blue"]`.
- Days are in UTC, today included.

Click a header to sort. A field whose name has a dot or starts with `$` can be neither sorted nor filtered by its column. On a view or a time series without a sort, documents may be repeated or missed from one page to the next.

## Editing

On a read-write connection, change cells, add rows and delete them [as in any table](Edit-Rows). **Review Changes** shows them as statements of the MongoDB shell. Rowdeo sends the same changes as values, never as text.

- **Values keep their type.** An int stays an int, a long a long, and a decimal all its digits. In a column of type `number`, a value keeps the type it has in its document. A value that does not fit is refused before anything is written.
- **Objects and arrays** are edited as JSON, with the types written as [in the cell](#documents-as-rows).
- **Missing, `NULL` and empty** stay three things. **Set NULL** writes a `null`. In a new document, **Leave Out** leaves the field out. To take a field out of an existing document, use `$unset` in a query.
- **A document that changed is left alone.** Rowdeo sends the whole document as you loaded it, and the server only writes if it is still the same, fields that the grid does not show included. If only the type of a number changed since, from int to long for example, the grid cannot see it: your value takes the new type.

The tab says why a cell cannot be changed:

| What | Why |
| --- | --- |
| The `_id` of an existing document | The server never changes it. Add another document, and delete this one. |
| Columns of type `mixed`, and `(other fields)` | One cell can hold several types or several fields. |
| Binary data, regular expressions, timestamps and other rare types | Their text does not hold all of them. |

| Collection | Add | Change and delete |
| --- | --- | --- |
| Ordinary, or capped | yes | yes |
| Time series | yes, but the server gives them no `_id` | no: the server cannot change one document |
| View | no | no |

**Several changes at once** are all or nothing on a replica set, in one transaction. A server alone has no transactions, and neither do capped collections and time series: there, after an error, the changes before it stay. The review says so first, and the error then says how many were written.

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
| That write | `insertOne`, `insertMany`, `updateOne`, `updateMany`, `replaceOne`, `deleteOne`, `deleteMany` |
| After `find` | `sort`, `limit`, `skip`, `projection`, `hint`, `collation`, `min`, `max`, `maxTimeMS`, `comment`, `allowDiskUse`, `count` |
| The plan of a query | `.explain()` or `.explain("executionStats")` at its end |
| Another collection or database | `db.getCollection("odd name")`, `db["odd name"]`, `db.getSiblingDB("other").orders` |
| Values | `ObjectId`, `ISODate`, `new Date`, `NumberInt`, `NumberLong`, `NumberDecimal`, `Double`, `UUID`, `BinData`, `Timestamp`, `RegExp`, `/text/i`, `MinKey`, `MaxKey`, and extended JSON such as `{ "$oid": "…" }` |

While you type, Rowdeo suggests collections, methods, fields, operators, stages and types of values. Fields come from the first 100 documents of the collection. After a stage that changes the documents, such as `$group`, it still suggests those of the collection.

`F12` on the name of a collection opens the statements that make it again in the MongoDB shell: its options, its validation rules and its indexes, or the pipeline of a view.

It is not JavaScript: there are no variables, functions, loops or calculations, and commands on collections, indexes or accounts do not run. A date without a time zone is in UTC, and an integer too large for an int is a long, where the shell would round it beyond 2<sup>53</sup>.

### Statements that write

```js
db.orders.updateMany({ status: "new" }, { $set: { status: "sent" } })
```

They only run on a read-write connection. Rowdeo asks before it runs:

- an `updateMany` or a `deleteMany` whose filter is `{}`, which touches every document;
- an `aggregate` with `$out`, which replaces a whole collection, or `$merge`, which writes in one.

As with [a forgotten `WHERE`](Run-Queries#a-forgotten-where), this is a help and not a protection.

The number of rows affected counts the documents that really changed: one that already had the new value does not count.

**A statement is not all or nothing.** After an error, the documents that `insertMany` had inserted stay, and Rowdeo says how many. For `updateMany` and `deleteMany`, the server does not say it, so Rowdeo cannot either. **Cancel** does not undo what is written.

Options are `upsert`, `arrayFilters`, `collation`, `hint`, `sort`, `let`, `ordered`, `comment` and `maxTimeMS`, where MongoDB has them. `bulkWrite`, `findOneAndUpdate` and its cousins, `writeConcern`, and `explain` on a write are not read yet.

## Search

[Searching](Search) for a value looks in every field of the first level of each document, even in fields that the tree does not show. No index can help, so each collection is read whole, for 10 seconds at most. On a large one, prefer a filter on a field that has an index.

The server turns the values into text, and older versions cannot do it for all of them:

| Values | MongoDB 7 | MongoDB 8 | MongoDB 9 |
| --- | --- | --- | --- |
| Objects and arrays | not searched | not searched | searched |
| UUID and binary | not searched | searched | searched |
| Regular expressions and timestamps | not searched | not searched | searched |

The results count the columns that were left out, among those of the first 100 documents.

## Relations

MongoDB declares no links between collections, so [all of them are guesses](Follow-Relations#declared-or-guessed). `customerId` or `customer_id` may lead to the `_id` of `customer` or `customers`. A field of type `objectId` is enough without the `Id`: `author` may lead to `authors`.

Rowdeo reads the names and types of the fields in 20 documents of each collection of the database, and no value. Views are left out, and so are links kept inside objects or arrays.

## What else works

- [Export](Export-Rows) and [copy](Copy-Rows), except as SQL.
- [Compare](Compare-Tables), without writing the differences, and [join or stack](Join-or-Stack), also with other databases.
- [Charts](Charts), [pivot tables](Pivot-Tables) and [documents](Documents).
- [History and library](History-and-Library). A query that looks like it holds a secret is left out, and so is one that Rowdeo cannot read.

Not yet: importing, Explore, formatting and parameters.
