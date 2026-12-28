# Activity of a server

**Show Activity**, in the menu of a connection, says what its server does now: who is connected, what runs, who waits for whom, and how its replicas follow.

It works on a [read-only](Connections#read-only-and-read-write) connection. Ending something takes a read-write one.

It shows the present only, not the slow queries of the past.

## Sessions

Those that need you come first:

- **Waiting for a lock.** With what they wait for, and which session holds it. That one says how many it holds up.
- **Running.** The longest first.
- **Doing nothing, with a transaction open.** It keeps its locks, and can hold up others for as long as it stays there.
- **Idle.** Closed at first.
- **Hidden from this account.** The server says that they are there, not what they do.

Open one for its whole statement, who runs it and from where. A session that runs nothing shows its last statement, where the server keeps it.

The connection that reads the page is left out. Your other connections, those of Rowdeo too, are in the list.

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
| MongoDB | An operation | It does not say | The role `clusterMonitor` |

To stop the work of someone else, the account needs one more right, such as `pg_signal_backend` in PostgreSQL, `CONNECTION_ADMIN` in MySQL, `ALTER ANY CONNECTION` in SQL Server or `killop` in MongoDB. Without it, the server refuses and Rowdeo shows its answer.

What the account may not read is said at the bottom of the page.

## Limits

- Only the server that answers is read, not the others of a cluster.
- In SQL Server, a table that changes in an open transaction locks its name too: Rowdeo says so instead of waiting for it.
- MySQL and MariaDB do not give the last statement of a session that runs nothing.
- ClickHouse lists queries, not the sessions that run none.
- MongoDB drops by itself a transaction that does nothing, after about a minute: Rowdeo shows it, without a button.
- The databases that only speak the protocol of another one, such as CockroachDB or TiDB, do not have this page. Neither do SQLite, Cloudflare D1 and DuckDB, which have no sessions to show.
