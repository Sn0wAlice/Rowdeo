# Explore a table

**Explore** shows a table or a view as a dashboard instead of rows. Open it with the chart button next to a table in the tree, or switch between **Rows** and **Explore** at the top of a [table tab](Browse-Tables#the-table-tab).

![A table as a dashboard: totals, what stands out, and a chart for each column](images/explore.webp)

## What you see

- **Totals:** the rows, the period covered by the first column of dates, how much of the table is filled (not `NULL`), and the number of columns.
- **What stands out:** up to three things found on their own. A period with at least twice the usual number of rows, a value that takes much more than its share, and two columns of numbers that move together. Nothing is shown when nothing is clear.
- **A card per column:** bars for numbers and dates, the most frequent values for texts, booleans and enums. Below, how much is filled and how many different values there are.

Click the name of a column to see its chart in full, with its lowest, mean and highest values.

## Filter by clicking

Click a value, or a bar in the full chart, to keep only its rows. The condition goes in the `WHERE` field, where you can read and change it. Another click adds to it. The funnel of a column [filters it](Filters) by any value or period. **Rows** then shows the rows behind the numbers, and **Clear Filter** goes back to the whole table.

## What the numbers cover

The first line always says it:

| It says | It means |
| --- | --- |
| All … rows | Every row was read. |
| Sample | The table is big: only some rows were read, taken at random. Rare values can be missing. |
| Only the first … rows | The server could not pick rows at random. The others may look quite different. |
| … matching rows among the first … rows | On MongoDB, only these rows were filtered. Others may match further. |

**Read All Rows** counts everything. It can take a while and load the server; **Cancel** stops it there too. Percentages are always those of the rows that were read.

Where the limits are depends on the database:

| Database | All rows are read up to | Beyond |
| --- | --- | --- |
| [PostgreSQL](PostgreSQL#exploring), Greenplum | 1 million rows and 512 MB | A sample |
| TimescaleDB | 1 million rows and 512 MB | A sample. The first 100,000 rows of a hypertable with compressed chunks, whatever its size. |
| [ClickHouse](ClickHouse#exploring) | 10 million rows and 4 GB | A sample if the table was created for it, otherwise the first million rows |
| [Cloudflare D1](Cloudflare-D1#rows-read-are-counted) | 10,000 rows | The first 10,000 rows |
| [SQLite, PocketBase, libSQL](SQLite#exploring) | 1 million rows and 512 MB, or 100,000 rows in a bigger file | The first 100,000 rows |
| [DuckDB, CSV, Parquet, Excel, Avro, Arrow](DuckDB#exploring) | 10 million rows, or 256 MB for a data file | A sample of about 100,000 rows, or the first ones for views and data files |
| [MySQL, MariaDB, TiDB, SingleStore, Apache Doris, StarRocks](MySQL#exploring) | 200,000 rows and 512 MB | The first 100,000 rows |
| [MongoDB, Percona Server for MongoDB](MongoDB#exploring) | 200,000 documents and 256 MB, or 100,000 for a view or a time series | A sample of 10,000 documents, or the first ones |
| [SQL Server](SQL-Server#exploring) | 200,000 rows and 512 MB | A sample |
| [CockroachDB, YugabyteDB, RisingWave, QuestDB, H2](PostgreSQL-Family#exploring) | 200,000 rows | The first 100,000 rows |

The first rows are those of the primary key. SingleStore, Doris and StarRocks have no first rows in a table without a key: they return any 100,000 rows, maybe not the same ones for each column. Only the first 100,000 rows of a view are read.

## Good to know

- Each column is a query of its own. Rows written meanwhile can make two cards differ slightly.
- Documents, arrays and binary data are only checked for `NULL`.
- Columns named like identifiers (`id`, `customer_id`) are left out when looking for columns that move together, and only the first eight columns of numbers are compared.
- In SQLite, a column is measured by what it holds: dates written as text, such as `2024-02-29 12:00:00`, are dates.
- RisingWave cannot tell which columns move together. It draws no bars for a column with numbers of 20 digits or more.
- QuestDB shows the most frequent values of a `DECIMAL` column, not bars.
- Two columns that move together do not prove that one causes the other.
