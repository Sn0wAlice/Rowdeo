# Cloudflare D1

| | Cloudflare D1 |
| --- | --- |
| Where | the databases of a Cloudflare account |
| Edit rows | add, change and delete |
| Read-only | enforced by Cloudflare, with a token that can only read |

One connection is for one account. Rowdeo finds its databases and shows them in the tree: there is no database ID to copy.

## Connecting

1. In the dashboard of Cloudflare, create an API token with the permission **D1 Read**, or **D1 Edit** to change data. Give it no other permission.
2. In Rowdeo, choose **Cloudflare D1** and paste the token in **Token**.
3. Copy the **Account ID** from the dashboard. A token with only a D1 permission does not say which account it is for; with one that does, you can leave this empty.

The token goes to your system's secret storage, and is only ever sent to `api.cloudflare.com`.

## Read-only

Cloudflare refuses the writes of a token that only has **D1 Read**. Rowdeo checks it when a read-only connection opens, and the first time it uses each database: it asks to create a table, then for something that always fails, so that Cloudflare undoes it all. If the table was not refused, the token can write, and Rowdeo refuses to go on. Use a **D1 Read** token, or turn read-only off.

On a read-write connection, some things still need a read-only session, which its token cannot give:

- the blocks of [documents](Documents#read-only);
- the queries that you compare, join or stack. Whole tables work.

They fail with a message that says so. Add a second connection to the same account, with a **D1 Read** token, and use it for them.

## Rows read are counted

Cloudflare counts every row that a query reads, not only those it returns. Past the daily limit of the free plan, D1 refuses all queries until the next day, those of your site included. On a paid plan, they are billed past a certain number.

Rowdeo asks first when it is about to read whole tables: a search in the values, an export, a comparison, a join, an import from D1, or an exploration of all the rows. It does not ask for the queries you write.

[Explore](Explore-Tables) reads the first 10,000 rows. You can then ask for the whole table.

## Queries

A query runs in one database, and cannot read another one. Right-click a database and choose **New Query**. From the connection, or for an open file, Rowdeo asks which database to use.

In a [document](Documents), write the name of the connection, then that of the database: `connection: My account / shop`.

D1 gives numbers in a way that rounds the integers from 9,007,199,254,740,992. In the results of your queries, they start with `≈`. To see them exactly, write `CAST(id AS TEXT)`. The table tab, exports of tables and comparisons of tables always have the exact values.

## Editing

All the changes are sent together: D1 saves them all, or none. Each row is checked first: if it is not as you loaded it, nothing is written. If a column would turn your value into another, such as `007` into `7`, it is refused.

An [import](Import-Rows) goes 200 rows at a time. If it fails, the rows already written stay in an existing table, and Rowdeo says how many. A table made by the import is removed. If the connection is lost before D1 says that it made the table, Rowdeo removes nothing, since a table of yours may have that name: an empty table may stay, and the message says so.

If the connection is lost while D1 is writing, nobody can tell whether it was done. Rowdeo says so: refresh to see.

## Known limits

- Stopping a query stops the wait. D1 has no way to stop its work, which ends by itself after 30 seconds.
- There are no transactions: D1 refuses `BEGIN`. A script sent as one run is not undone when a statement fails.
- Cloudflare accepts 1,200 requests every five minutes from a user, for its whole API. Past that, Rowdeo shows how long to wait.
- A result has 50 MB at most.
- Backups, changes to the structure of a table, the check of indexes and values from another block of a document are not available.
