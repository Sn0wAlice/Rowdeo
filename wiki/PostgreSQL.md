# PostgreSQL

| | |
| --- | --- |
| Port | 5432, with or without TLS |
| Edit rows | add, and with a primary key change and delete |
| Read-only | enforced by the server |

TimescaleDB, CockroachDB, YugabyteDB, Greenplum, RisingWave, QuestDB and H2 speak the same protocol: see [their page](PostgreSQL-Family).

## Read-only

Two protections work together:

1. every connection starts with `default_transaction_read_only = on`;
2. each statement runs inside a read-only transaction that has already read something. From there PostgreSQL refuses to make it read-write, so a `SET` in your query does not open the door.

A statement cannot leave that transaction either: the server refuses several statements sent as one, and Rowdeo sends them one by one.

## Browsing

- All the databases you may connect to are listed. PostgreSQL needs one connection for each, which Rowdeo opens when you unfold it.
- System schemas are hidden. You can still query them.
- Partitions are not listed: their parent table shows their rows. It shows no size, which would not count them.
- The number of rows is the estimate of the server, and is missing until its first `ANALYZE`.

Queries run in the database of the connection, or in [the one that the file chooses](Run-Queries#which-connection-and-database). One query cannot read two databases: [join them](Join-or-Stack) instead.

## Exploring

[Explore](Explore-Tables) reads the whole table up to about a million rows and 512 MB, then a sample of about 100,000 rows. The server picks whole pages at random (`TABLESAMPLE SYSTEM`), so rows stored together come together. Views and foreign tables cannot be sampled: their first 100,000 rows are read.

## Editing

All the changes are saved in one transaction, or none. Before it changes a row, Rowdeo locks it and checks that every column still has the value you loaded. A lock held by someone else is waited for 10 seconds at most.

## Live messages

Right-click a database to [listen to its channels](Live-Messages): what `NOTIFY` sends comes in a tab.

## Backups

Right click a database to [back it up](Backups#postgresql) with `pg_dump`, and a read-write connection to restore a backup into a new database. This is not offered for the other databases that speak this protocol.

## Known limits

- `COPY ... FROM STDIN` and `COPY ... TO STDOUT` do not work.
- Functions written with `BEGIN ATOMIC` are cut at their first `;`. Those written between `$$` are fine, and so is [editing one from the tree](Procedures-and-Functions).
- `CALL` with [parameters](Run-Queries) may be refused behind a connection pooler such as PgBouncer, when it shares connections between transactions. Nothing runs then: start a transaction first, or connect to the server itself.
- Booleans are shown as the server sends them: `t` and `f`.
