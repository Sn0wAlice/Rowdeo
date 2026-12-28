# Check the indexes

Every index takes space and slows writes down. **Check Indexes…** lists those that may not be worth it, and the foreign keys that lack one, each with its proof. It says what it saw, and leaves the choice to you.

It is in the menu of the place that holds the tables: a schema, a database, or the connection itself for SQLite and libSQL. It only reads the catalog and the counters of the server, never your rows, and works on a [read-only](Connections#read-only-and-read-write) connection.

## The three lists

- **Indexes that repeat another one.** Another index of the table has the same columns, or begins with them. When two are the same, one of them stays out of the list. The sort order counts, and so does the kind of index: a hash index has no beginning. Indexes with an expression or a condition, such as `WHERE deleted_at IS NULL`, are not compared.
- **Indexes that were never read.** The server counted no read since the date shown, if it gives one. The only index of a foreign key is left out, even unread. An index that already repeats another one is not listed twice.
- **Foreign keys without an index.** No index begins with the columns of the key, so the server reads the whole table when a row it refers to is deleted or changes its key. On a small table that costs next to nothing.

A primary key or a unique index is never listed as repeated or unread: it guards your data, read or not.

## Before you drop an index

- **Look at the date.** Counters often start again with the server. An index that a monthly report needs looks unread for weeks.
- **Think of the replicas.** Each server counts its own reads. An index unread here may work hard there: check on each one.
- **Small tables mislead.** A server often reads them whole, and leaves their indexes aside.

## Change it

Open a finding to read its SQL. Nothing runs from this page. On a read-write connection, **Review in the Table Editor…** opens the [form of the table](Edit-Structure) with the change in it and shows the statements again: they only run once you confirm. On a read-only connection, copy the SQL.

**Check Again** reads everything again. After a change from the table editor, the page does it by itself.

## What each database can say

| | Reads of an index | Foreign keys without an index |
| --- | --- | --- |
| PostgreSQL | Yes. A crash sets the counters back to zero, and the start date is not always known. | Yes |
| MySQL | Since the server started. The account must be able to read `performance_schema`. | MySQL makes the index itself |
| MariaDB | Only if `userstat` or `performance_schema` is on. Both are off by default. With `userstat`, the account needs `PROCESS`, and there is no start date. | MariaDB makes the index itself |
| SQL Server | Since the server started. It takes `VIEW SERVER PERFORMANCE STATE`, or `VIEW SERVER STATE` before SQL Server 2022. | Yes |
| MongoDB, Percona | For the server that answered only. It takes the role `clusterMonitor`, or the action `indexStats`. | No foreign keys |
| SQLite, libSQL | Not counted | Yes |
| ClickHouse | Rowdeo knows no counter for data skipping indexes | No foreign keys |
| DuckDB | Rowdeo knows no counter | DuckDB makes the index itself |

Where the reads are not known, the page says why and still gives the other lists. Rowdeo never turns a counter on: it is a setting of the whole server.

The other databases do not have this check yet.
