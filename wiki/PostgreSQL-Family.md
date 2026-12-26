# Databases that speak the PostgreSQL protocol

Choose the right **Database type**: each of these has its own way to list tables, to sort pages and to refuse writes. [PostgreSQL](PostgreSQL) itself has its own page, and what it says holds here unless this page says otherwise.

| Database | Usual port | Edit rows | Read-only | Tested on |
| --- | --- | --- | --- | --- |
| TimescaleDB | 5432 | like PostgreSQL | enforced by the server | 2.32 |
| CockroachDB | 26257 | like PostgreSQL | enforced by the server | 26.4 |
| YugabyteDB | 5433 | like PostgreSQL | enforced by the server | 2025.2 |
| Greenplum | 5432 | like PostgreSQL | enforced by the server | 7.1 |
| RisingWave | 4566 | no | not possible: always read-write | 3.0 |
| QuestDB | 8812 | no | not possible: always read-write | 10.4 |
| H2 | 5435 | no | not possible: always read-write | 2.6 |

## Read-only

When a read-only connection opens, Rowdeo tries to make its transaction read-write. If the server lets it, the connection is refused: you probably chose the wrong database type.

RisingWave, QuestDB and H2 cannot enforce read-only, so their connections are always marked read-write. Use an account that has no right to write.

"No" under **Edit rows** is about the table tab. Your own SQL can still write.

## Exploring

[Explore](Explore-Tables) works on TimescaleDB and Greenplum as on [PostgreSQL](PostgreSQL#exploring). A hypertable with compressed chunks cannot be sampled: its first 100,000 rows are read.

On the others, it reads the whole table up to 200,000 rows, and the first 100,000 rows beyond. RisingWave cannot tell which columns move together, and draws no bars for a column with numbers of 20 digits or more. QuestDB shows the most frequent values of a `DECIMAL` column, not bars.

## TimescaleDB

Hypertables are listed as tables, and edited like them. Their chunks and the schemas of the extension are hidden. No size is shown for a hypertable: that of the parent alone means nothing.

## CockroachDB

A read-only connection reads the data as it was a microsecond ago, which is what makes the server hold. A query with its own `AS OF SYSTEM TIME` is therefore refused there: run it on a read-write connection.

A table without a primary key has a hidden one, `rowid`. Rowdeo does not show it, so rows can only be added to such a table.

## YugabyteDB

Use the port of YSQL, 5433. YCQL is another protocol, which Rowdeo does not speak.

## Greenplum

Foreign keys are accepted by the server and never enforced.

## RisingWave

Inserting a row whose key exists replaces the other one without a word. That is why the table tab does not write there.

## QuestDB

Use the port of the PostgreSQL protocol, not the one of the web console. Only QuestDB Enterprise can encrypt it: otherwise, set **Encryption** to **None**, on your own machine or through a tunnel.

## H2

H2 must run its PostgreSQL server, with the `-pg` option. It has no encryption. Binary data is shown in octal, as in `\000\377`.
