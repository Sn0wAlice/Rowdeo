<img src="https://raw.githubusercontent.com/Sn0wAlice/Rowdeo/main/extension/media/icon.png" width="96" alt="Rowdeo">

# Rowdeo

**Rope in your data.** Browse, query, edit and chart your databases without leaving VS Code.

Connections are read-only unless you say otherwise, and the database server enforces it. There is no telemetry: Rowdeo talks to your databases and to nothing else.

[Install it](Getting-Started#install) from the VS Code Marketplace or Open VSX.

## Use it

| Page | What it covers |
| --- | --- |
| [Getting started](Getting-Started) | Install, first connection, first query. |
| [Connections](Connections) | Every field of the form, read-only and read-write, passwords. |
| [Browse tables](Browse-Tables) | The tree and its layouts, how to go to a table, the table tab, filters and sorting. |
| [Filter rows](Filters) | By column, by period, with your own `WHERE`, and saved filters. |
| [Search a database](Search) | Find a value, a table or a column anywhere in a connection. |
| [See tables as a diagram](Diagrams) | The tables of a schema and their links, to read or to export as a PDF, an image or a web page. |
| [Follow relations](Follow-Relations) | From a row to the ones it is linked to, in other tables. |
| [Explore a table](Explore-Tables) | A table as a dashboard: totals, charts, and filters in a click. |
| [Edit rows](Edit-Rows) | Change, add and delete rows, and review the SQL before it runs. |
| [The row panel](Row-Panel) | One row as a form or as JSON, its shapes on a map, and one value for several rows. |
| [Display formats](Display-Formats) | Show a column as amounts, percentages, links, indented JSON and more. |
| [Run queries](Run-Queries) | SQL files, the connection and database of each one, suggestions, transactions, parameters, big results. |
| [Build a query](Build-Queries) | Join tables, pick columns and conditions, and see the SQL as you go. |
| [Execution plans](Execution-Plans) | How the server runs a statement, and which step weighs the most. |
| [History and library](History-and-Library) | Find what you ran, keep your queries in folders and your tables at hand. |
| [Charts](Charts) | Bars, lines, areas, pies and points, from any grid. |
| [Pivot tables](Pivot-Tables) | Group, cross and add up the rows of any grid, by drag and drop or with the keyboard. |
| [Documents](Documents) | Markdown files with charts of your own data, in `.rdeo`. |
| [Copy rows](Copy-Rows) | Select cells, and copy them as CSV, JSON, SQL and more. |
| [Export rows](Export-Rows) | Write a table or a query to CSV, Excel, JSON, Parquet, SQL or a web page. |
| [Import rows](Import-Rows) | Read a file or another table into a table, new or not. |
| [Edit the structure of a table](Edit-Structure) | Change or make a table in a form: columns, keys, checks and indexes. |
| [Check the indexes](Check-Indexes) | Those that repeat another or were never read, and foreign keys without one. |
| [Compare two structures](Compare-Structures) | What differs between the tables of two schemas, and the SQL to bring one to the other. |
| [Actions on tables](Table-Actions) | Rename, empty or drop a table, or write a script from it. |
| [Procedures and functions](Procedures-and-Functions) | Read, run and edit them, without writing over the change of somebody else. |
| [Migrations](Migrations) | What Flyway, Prisma or Rails ran, what is pending and what failed. |
| [Activity of a server](Activity) | Who is connected, what runs, who blocks whom, which statements cost the most, and how to stop one. |
| [Users and roles](Users-and-Roles) | Who can connect, what each may do, and how to change it. |
| [Compare tables](Compare-Tables) | Find what differs between two tables or queries, and make one like the other. |
| [Join or stack](Join-or-Stack) | Put the rows of tables, queries and files together, even from different databases. |
| [Back up and restore](Backups) | Copy a SQLite, PocketBase, DuckDB or PostgreSQL database into a new file, and bring it back. MySQL and MariaDB: copy only. |
| [Live messages](Live-Messages) | Watch what `NOTIFY` sends, in PostgreSQL. |
| [Shortcuts and settings](Shortcuts-and-Settings) | Everything the keyboard does, and the settings. |
| [Security](Security) | What Rowdeo guarantees, and what it cannot. |
| [Troubleshooting](Troubleshooting) | Messages you may meet, and what to do. |

## Databases

| Database | Browse and query | Edit | Read-only enforced by the database |
| --- | --- | --- | --- |
| [PostgreSQL](PostgreSQL) | yes | add, update, delete | yes |
| [TimescaleDB](PostgreSQL-Family#timescaledb) | yes | add, update, delete | yes |
| [CockroachDB](PostgreSQL-Family#cockroachdb) | yes | add, update, delete | yes |
| [YugabyteDB](PostgreSQL-Family#yugabytedb) | yes | add, update, delete | yes |
| [Greenplum](PostgreSQL-Family#greenplum) | yes | add, update, delete | yes |
| [RisingWave](PostgreSQL-Family#risingwave) | yes | no | no |
| [QuestDB](PostgreSQL-Family#questdb) | yes | no | no |
| [H2](PostgreSQL-Family#h2) | yes | no | no |
| [MySQL, MariaDB](MySQL) | yes | add, update, delete | yes |
| [TiDB, SingleStore](MySQL) | yes | add, update, delete | no |
| [Apache Doris](MySQL#editing) | yes | add; update and delete on some tables | no |
| [StarRocks](MySQL#editing) | yes | no | no |
| [SQL Server](SQL-Server) | yes | add, update, delete | yes |
| [ClickHouse](ClickHouse) | yes | add only | yes |
| [MongoDB, Percona Server for MongoDB](MongoDB) | yes | add, update, delete | yes |
| [SQLite](SQLite) | yes | add, update, delete | yes |
| [PocketBase](SQLite#pocketbase) | yes | add, update, delete | yes |
| [libSQL](SQLite#libsql) | yes | add, update, delete | no |
| [Cloudflare D1](Cloudflare-D1) | yes | add, update, delete | yes, with a token that can only read |
| [DuckDB](DuckDB) | yes | add, update, delete | yes |
| [CSV, Parquet](DuckDB#opening-a-data-file) | yes | no | no |
| [Excel, Avro, Arrow](DuckDB#opening-a-data-file) | yes | no | yes |

More are being written. A database is listed here once it passes the same tests as the others, on a real server or file.

## Work on it

[Development](Development) explains how Rowdeo is built, and how to add a database.

> These pages are generated from the [`wiki/`](https://github.com/Sn0wAlice/Rowdeo/tree/main/wiki) folder of the repository. Edit them there: changes made here are overwritten.
