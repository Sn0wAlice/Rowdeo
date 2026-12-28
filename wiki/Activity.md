# Activity of a server

**Show Activity**, in the menu of a connection, says what its server does now: who is connected, what runs, who blocks whom, how its replicas follow, and which statements cost it the most.

It works on a [read-only](Connections#read-only-and-read-write) connection. Ending something takes a read-write one.

## Sessions

Those that need you come first:

- **Waiting for a lock.** As a tree: the session that holds the lock is at the top, whatever it does, and those that wait are under it. Each line says what it waits for, and since when its transaction is open. The top one says how many it holds up in all.
- **Running.** The longest first.
- **Doing nothing, with a transaction open.** It keeps its locks, and can hold up others for as long as it stays there.
- **Idle.** Closed at first.
- **Hidden from this account.** The server says that they are there, not what they do.

Open one for its whole statement, who runs it and from where. A session that runs nothing shows its last statement, where the server keeps it.

The connection that reads the page is left out. Your other connections, those of Rowdeo too, are in the list.

In the tree, a session that waits for several others is shown once, and its line names them all. When the server does not say who holds a lock, the session that waits is alone at the top.

## Heaviest statements

At the bottom of the page, closed at first: the 50 statements that took the most time in all, with their runs, their average and the longest one. A fast statement that runs all day can come before a slow one. Open one for its text, and for the rows it read and returned where the server counts them.

They come from what the server counts by itself. Rowdeo turns nothing on: when the server counts nothing, the page says what an administrator can change.

| | Where they come from | What they cover |
| --- | --- | --- |
| PostgreSQL | The extension `pg_stat_statements`. It takes a setting and a restart, then `CREATE EXTENSION` in the database of the connection | All the databases, since the counters last started again |
| MySQL | `performance_schema` | Since the server started |
| MariaDB | `performance_schema`, which is off by default and takes a restart | Since the server started |
| SQL Server | The Query Store of each database, on by default in those made since 2022 | About the last 24 hours |
| ClickHouse | `system.query_log` | The last 24 hours |
| MongoDB, Percona | The profiler of each database, off by default. It only keeps the slow operations, and only the last ones | The last 24 hours at most |

- The same statement with other values counts as one. PostgreSQL, MySQL, MariaDB and ClickHouse hide most values. SQL Server and MongoDB show one of the statements as it was sent, with its values.
- MySQL and MariaDB can leave out the statements that a program prepares, above all when it closes them after each run.
- They are read when you open the list, then with **Refresh**. The automatic refresh leaves them alone, since reading them costs the server more.

## Figures

They are those of the server. A counter only says how much it counted, often since the server started: read the page again, and it becomes a speed since the last reading.

## Refresh

By hand, unless you choose **Every 5 seconds** or **Every 30 seconds**. Nothing is read while the tab is hidden, and it stops after an error.

These statements are those of other people, and may hold personal data. Rowdeo writes them nowhere, and forgets them when you hide or close the tab.

## Stop a statement or end a session

On a read-write connection, open the session:

- **Stop Statement…** stops what it runs. The session stays.
- **End Session…** closes its connection. The server undoes its open transaction, and that can take a while.

Before that, Rowdeo reads the session again and shows who it is, what it does and the exact statement that will be sent. If the session changed since, nothing is sent. Neither can be undone.

A statement can still end, and another one start, in the few milliseconds before the server gets the order: that other one would then stop.

## What each database gives

| | Stops | Who holds a lock | To see everything, the account needs |
| --- | --- | --- | --- |
| PostgreSQL | A statement or a session | Yes | The role `pg_read_all_stats` or `pg_monitor` |
| MySQL | A statement or a session | Yes | The privilege `PROCESS`, `REPLICATION CLIENT`, and `SELECT` on `performance_schema` |
| MariaDB | A statement or a session | For rows, not for whole tables | The privileges `PROCESS` and `SLAVE MONITOR` |
| SQL Server | A session | Yes | `VIEW SERVER PERFORMANCE STATE`, or `VIEW SERVER STATE` before 2022 |
| ClickHouse | A query | It does not say | `SELECT` on the tables of `system` |
| MongoDB, Percona | An operation | It does not say | The role `clusterMonitor` |

To stop the work of someone else, the account needs one more right, such as `pg_signal_backend` in PostgreSQL, `CONNECTION_ADMIN` in MySQL, `ALTER ANY CONNECTION` in SQL Server or `killop` in MongoDB. Without it, the server refuses and Rowdeo shows its answer.

What the account may not read is said at the bottom of the page.

## Limits

- Only the server that answers is read, not the others of a cluster.
- In SQL Server, a table that changes in an open transaction locks its name too: Rowdeo says so instead of waiting for it.
- MySQL and MariaDB do not give the last statement of a session that runs nothing.
- ClickHouse lists queries, not the sessions that run none.
- MongoDB drops by itself a transaction that does nothing, after about a minute: Rowdeo shows it, without a button.
- The databases that only speak the protocol of another one, such as CockroachDB or TiDB, do not have this page. Neither do SQLite, Cloudflare D1 and DuckDB, which have no sessions to show.
