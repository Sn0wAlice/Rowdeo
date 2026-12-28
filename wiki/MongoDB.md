# MongoDB

| | |
| --- | --- |
| Works with | MongoDB 7.0, 8.0 and 9.0, and Percona Server for MongoDB 9.0 |
| Port | 27017, with or without TLS |
| Edit documents | [add, change and delete](#editing) |
| Read-only | enforced by the server, [because Rowdeo asks for it with each command](#read-only) |

Other databases that speak the protocol of MongoDB, such as FerretDB, are not supported: they ignore what keeps a connection read-only, so Rowdeo refuses to open one as such.

## Connecting

Paste the address you were given, `mongodb://…` or `mongodb+srv://…`, in **Host**: it fills in the other fields. The address leaves the field at once, and its password goes to the **Password** field, then to the secret storage of your system. Pasting an address never turns encryption off.

- **Host** is one server, or several with commas: `a.example.com,b.example.com:27018`. Those without a port use the one of the **Port** field.
- **Database** is what `db` stands for in your queries, unless [a file chooses another one](Run-Queries#which-connection-and-database). Left empty, it is `test`, as in the MongoDB shell.
- **User** can stay empty on a server without accounts.
- **Database of the account** is `authSource` in an address. Left empty, Rowdeo looks for the account in `admin`, then in the database that it opens. Fill it in if your account is declared anywhere else than in `admin`: files can then use other databases.

### Options of an address

Rowdeo reads `authSource`, `replicaSet`, `directConnection`, `authMechanism`, `tls` and `tlsCertificateKeyFile`. It tells you which others it does not use, such as `retryWrites` or `w`. It refuses the address when an option is unknown, or asks not to check the server, such as `tlsInsecure` or `tlsAllowInvalidCertificates`.

For a server with a certificate authority of its own, `tlsCAFile` is not used: [add the authority to your system](Connections#encryption).

### Atlas and other mongodb+srv addresses

The DNS then says which servers to use. Rowdeo asks it each time you connect, and does not trust the answer:

- every server must be in the domain of the address, or nothing is opened;
- the DNS may only give the replica set and the database of the account, and no other option;
- TLS is always on, and each server must have a certificate for its own name.

These addresses are tested with a DNS server and a replica set of our own. **MongoDB Atlas itself has not been tried.** Its serverless and load-balanced addresses (`loadBalanced`) cannot be opened.

### Replica sets

With several servers, a `mongodb+srv` address or the name of a **Replica set**, Rowdeo asks them all, and those they tell of, which one is the primary.

- A **read-write** connection only goes to the primary. When there is none, Rowdeo waits up to 15 seconds for the members to choose one, then says what each of them answered.
- A **read-only** connection prefers the primary, and otherwise reads another member. Its data may then be a moment behind.
- With **one server and no name**, Rowdeo talks to that one only. This is what you need through a tunnel. If it is a secondary, only a read-only connection opens.

Members give their own addresses, so your computer must be able to reach them by these names.

When the primary changes while something runs, Rowdeo says so and **never runs it again by itself**. A statement or an edit that was writing may be written: look before you run it again. Several edits in one transaction are all written, or none. The next query finds the new primary.

### Accounts

| Account | |
| --- | --- |
| Password, SCRAM-SHA-256 | yes |
| Password, SCRAM-SHA-1 | only if the account has nothing better, and only with TLS or on your own computer |
| Client certificate, X.509 | yes, with TLS |
| LDAP, Kerberos, AWS, OIDC | no |

Accounts made before MongoDB 4.0 often only have SCRAM-SHA-1. Without encryption, somebody on the network could make Rowdeo believe it of any account, so it refuses. Setting the password again on a recent server gives the account SCRAM-SHA-256.

For a **client certificate**, choose the PEM file that holds the certificate and its private key, and leave the user empty. Rowdeo saves the path of the file, never the key, and reads it each time it connects. If the key has a passphrase, type it as the password: it goes to the secret storage. A key encrypted in the old way of OpenSSL is refused, and the message says how to convert it.

With a user, the certificate is shown to the server and the password signs in. The key must then have no passphrase.

## Read-only

MongoDB has no read-only session. Rowdeo asks the server for one command at a time, in a way that it only accepts for reading:

- each command says `readConcern: majority`, which the server refuses on everything that writes: `insert`, `update` and `delete` of every kind;
- each `aggregate` ends with one more stage that does nothing. The server only accepts `$out` and `$merge` at the very end, so it refuses them.

Inside a transaction, the server would accept this on a write. So Rowdeo never sends a transaction on a read-only connection.

This holds even for an administrator. Rowdeo checks that the server does refuse each time it opens a connection to it, after a change of primary too. If it does not, the connection is not opened.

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

## Exploring

[Explore](Explore-Tables) works for collections, views and time series. Nothing declares the fields of a collection, so the server first lists those of the documents that are read, with all their types.

A field is rarely the same everywhere, and its card says how:

- `missing 50% · null 1% · empty 2%`: half of the documents do not have the field, one in a hundred has a `null`, and two an empty text, list or object. **Filled** counts the others and the empty ones.
- `int 75% · string 25%`: the field has several types. Its numbers are only drawn when all its values are numbers.

Click the name of a field to see each type with its number of documents, and click a type to keep only those. `1` and `1.0` are one value, as for the server. Lists, objects and binary data are counted, but not compared.

| Collection | What is read |
| --- | --- |
| Up to 200,000 documents and 256 MB | All of them |
| Larger | 10,000 documents at random. Each field has its own sample, so two cards can differ slightly. |
| Larger, with too few documents for that | The first ones, up to 256 MB |
| View or time series | The first 100,000 documents |

A filter applies to the documents that are read, not to the whole collection: a rare value would otherwise have the server read everything. The first line says so. **Read All Rows** reads them all.

The server stops after 30 seconds on one field, or 10 minutes when you asked for all the documents. **Cancel** stops it at once. A collection with more than 200 fields has a card for the 200 most common ones, and one for `(other fields)`.

## Importing

[Import](Import-Rows) a file or a table of any connection into a collection, or into a new one from the menu of the database. MongoDB declares no types, so you choose the name and the type of each field, and **Review Documents** shows the first ones as they will be.

| From | To |
| --- | --- |
| Integers | `long` |
| Decimals | `decimal`, up to 34 digits. A column declared with more becomes a `string`, which keeps them all. PostgreSQL does not always say it: a longer number is then refused, never rounded. |
| Floats | `double` |
| Dates and times | `date`. Without a time zone, they are read as UTC. |
| Bytes | `binData` |
| Texts, and the rest | `string`. Nothing is guessed from a text, not even JSON or an identifier. |
| A field of another collection | The same type. Several types of numbers become `decimal`, and a `mixed` field keeps the type of each value. |

Other types are `int`, `bool`, `objectId`, `uuid`, `object`, `array` and `mixed`: the last three read JSON. In a collection that exists, a field with the same name proposes its type.

- **A value that does not fit is refused,** with its row and its field. A `date` stops at the millisecond, so a time with microseconds is refused too: choose `date(ms)` to cut it, or `string` to keep it.
- **`NULL` is written as `null`.** A field that a document of another collection does not have is left out.
- **What you choose for a column holds for every document.** The page shows the columns of the first thousand documents. When a later one has a value of another type in one of them, that value comes through `(other fields)`: not at all if you left the column out, and under the new name if you renamed it. If you left `(other fields)` out, the row is refused with its number, since the value would be lost. This is true for an import into any database.
- **`(other fields)` also brings the fields that the page never showed,** whatever their names. Leave it out to import only the columns that you see.
- **Names** with a dot, or that start with `$`, are refused: MongoDB would look for a field inside another one, or for an operator. Change them in the page. Inside an object, they stay as they are.
- **A column named `_id`** becomes the `_id` of the documents. One that is already there, or that comes twice, stops the import, and so does a `NULL`. No document is ever replaced. Without this column, MongoDB gives each document its own.

**After an error or Cancel,** a new collection is removed. Until all its documents are there, it has a temporary name that starts with `rowdeo_import_`, so Rowdeo can only remove its own, and refuses the final name if somebody took it meanwhile. If your computer stops in the middle, that temporary collection stays: drop it.

In a collection that exists, an import is not all or nothing: a transaction is limited in size and time. The documents written before the error stay, and the message counts them. If the connection is lost, Rowdeo says what it knows was written, and which rows may be. It never sends them again.

Views and capped collections cannot receive an import: a capped one would delete its oldest documents to make room. Rules, indexes and other options are not copied from another collection.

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

Not yet: formatting and parameters.
