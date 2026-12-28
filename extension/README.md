# Rowdeo

**Rope in your data.** Browse, query, edit and chart your databases without leaving VS Code.

PostgreSQL, MySQL, MariaDB, SQL Server, ClickHouse, MongoDB, SQLite, DuckDB and [more](#databases). CSV, Parquet and Excel files too. Read-only until you say otherwise, and no telemetry.

[Get started](https://github.com/Sn0wAlice/Rowdeo/wiki/Getting-Started) · [Documentation](https://github.com/Sn0wAlice/Rowdeo/wiki) · [Security](https://github.com/Sn0wAlice/Rowdeo/wiki/Security) · [Report a problem](https://github.com/Sn0wAlice/Rowdeo/issues)

![Several databases in the side bar, with the columns of a table, and its rows on the right](https://raw.githubusercontent.com/Sn0wAlice/Rowdeo/main/wiki/images/table.webp)

Rowdeo runs on Windows, Linux and Macs with Apple silicon. On an Intel Mac, [build it from source](https://github.com/Sn0wAlice/Rowdeo/wiki/Getting-Started#build-it-yourself).

## Get started

1. Open the Rowdeo view in the activity bar and choose **Add Connection**.
2. Fill in the form, then **Test Connection** and **Save**.
3. Click a table to see its rows. Or open a `.sql` file and press `Cmd+Alt+Enter` on macOS, `Ctrl+Alt+Enter` elsewhere: Rowdeo asks which connection to use the first time.

## Reports that query your database

A `.rdeo` file is Markdown with live charts. Write your text, add a `rowdeo` block with a query, press **Run**: the chart appears next to what you wrote.

![A .rdeo file on the left, and its preview on the right with a donut and an area chart](https://raw.githubusercontent.com/Sn0wAlice/Rowdeo/main/wiki/images/document.webp)

The donut is just this:

````markdown
```rowdeo
connection: Shop
chart: donut
title: Sales by category

SELECT category, sum(amount) AS sales
FROM orders JOIN products ON products.id = product_id
GROUP BY category
```
````

Bars, lines, areas, pies, donuts, points, one big number, a table, or a calendar of activity:

![A year of orders as a calendar, with a square for each day](https://raw.githubusercontent.com/Sn0wAlice/Rowdeo/main/wiki/images/calendar.webp)

Opening a file never queries anything: you decide when it runs. The file holds no data and no password, so it goes in Git like any other. [All the settings of a block](https://github.com/Sn0wAlice/Rowdeo/wiki/Documents)

## Explore a table in one click

**Explore** turns a table into a dashboard: totals, a chart for each column, and what stands out. Click a value to filter by it.

![The orders table as a dashboard, with a chart for each column](https://raw.githubusercontent.com/Sn0wAlice/Rowdeo/main/wiki/images/explore.webp)

In the table itself:

- [Filter](https://github.com/Sn0wAlice/Rowdeo/wiki/Filters) a column by value or by period, write your own `WHERE`, and save the filters you use often.
- [See the tables of a schema as a diagram](https://github.com/Sn0wAlice/Rowdeo/wiki/Diagrams), with their columns and links, and export it as a PDF, an image or a web page.
- [Follow a row](https://github.com/Sn0wAlice/Rowdeo/wiki/Follow-Relations) to the ones it is linked to, in both directions. Links that no foreign key declares are guessed from the names, and shown as guesses.
- [Open a row](https://github.com/Sn0wAlice/Rowdeo/wiki/Row-Panel) on the side, as a form or as JSON.
- [Format](https://github.com/Sn0wAlice/Rowdeo/wiki/Display-Formats) a column as amounts, percentages, links or indented JSON. Only the display changes.
- [Search](https://github.com/Sn0wAlice/Rowdeo/wiki/Search) a value, or the name of a table or column, in a whole connection.

## Edit, and read the SQL before it runs

On a read-write connection, double-click a cell to change it. Add, duplicate or delete rows, undo what you regret. Nothing is written until you have seen the SQL and confirmed it.

![Three changes to a table, and the SQL to review before saving them](https://raw.githubusercontent.com/Sn0wAlice/Rowdeo/main/wiki/images/edit.webp)

Most databases save all the changes or none, and need a primary key to update and delete. [What each one allows](https://github.com/Sn0wAlice/Rowdeo/wiki/Edit-Rows#what-each-database-allows)

Right-click a table in the tree to [change its columns, keys and indexes](https://github.com/Sn0wAlice/Rowdeo/wiki/Edit-Structure) in a form, to [rename, empty or drop it](https://github.com/Sn0wAlice/Rowdeo/wiki/Table-Actions) the same way, or to generate its `CREATE`, `INSERT` and other scripts. [Procedures and functions](https://github.com/Sn0wAlice/Rowdeo/wiki/Procedures-and-Functions) are there too, to read, run and edit.

[See the migrations](https://github.com/Sn0wAlice/Rowdeo/wiki/Migrations) of Flyway, Prisma or Rails that are applied, pending or failed, next to the files of your project.

[See what the server does](https://github.com/Sn0wAlice/Rowdeo/wiki/Activity): sessions, who blocks whom, figures, replication and the heaviest statements, and stop what holds up the others.

[Find your way in a big database](https://github.com/Sn0wAlice/Rowdeo/wiki/Browse-Tables#go-to-a-table): go to a table by its name, filter the tree, and group its tables by type or by prefix.

[See who can do what](https://github.com/Sn0wAlice/Rowdeo/wiki/Users-and-Roles): users, roles and rights, and change them after you read the SQL.

## Query, then draw the result

Run a whole `.sql` file or just the selection. Tables, columns, keywords and enum values are suggested as you type, and any result becomes a [chart](https://github.com/Sn0wAlice/Rowdeo/wiki/Charts).

![A query, and its result as a bar chart](https://raw.githubusercontent.com/Sn0wAlice/Rowdeo/main/wiki/images/chart.webp)

- **Each file knows where it runs.** It keeps its [connection and its database](https://github.com/Sn0wAlice/Rowdeo/wiki/Run-Queries#which-connection-and-database), shown in the status bar. No `USE` to write.
- **Big results are fine.** Rows load in batches, and no number is rounded on the way.
- **Cancel for real.** Stopping a query stops it on the server too.
- **Find it again.** [History and library](https://github.com/Sn0wAlice/Rowdeo/wiki/History-and-Library) keep what you ran and the queries you save, on your computer only.
- **Read SQL faster.** Format a file without changing anything but spaces, and press `F12` to go to an alias or to the definition of a table.

### No SQL at hand? Build it

Join tables with the mouse or the keyboard, pick columns, conditions and totals, and watch the [SQL write itself](https://github.com/Sn0wAlice/Rowdeo/wiki/Build-Queries).

![Three joined tables in the query builder, with the SQL on the right](https://raw.githubusercontent.com/Sn0wAlice/Rowdeo/main/wiki/images/builder.webp)

### Slow query? See why

The [execution plan](https://github.com/Sn0wAlice/Rowdeo/wiki/Execution-Plans) shows how the server runs a statement, with the heaviest step in words. An estimate does not run the statement. Measuring it does, so Rowdeo asks first where it could write. Two plans can be compared side by side.

[Check the indexes](https://github.com/Sn0wAlice/Rowdeo/wiki/Check-Indexes) of a schema to find those that repeat another or were never read, and the foreign keys without one.

[Compare the structure](https://github.com/Sn0wAlice/Rowdeo/wiki/Compare-Structures) of two schemas, such as test and production, and get the SQL that brings one to the other.

![A query, and its measured plan with the step that takes the most time](https://raw.githubusercontent.com/Sn0wAlice/Rowdeo/main/wiki/images/plan.webp)

## Cross it in a pivot table

Group, cross and add up the rows of any table or result, by drag and drop or with the keyboard, then draw them. Sums of decimals and big integers are exact.

![Sales by country and by category in a pivot table](https://raw.githubusercontent.com/Sn0wAlice/Rowdeo/main/wiki/images/pivot.webp)

## Move data around

|                                                                             |                                                                                                                                                                       |
| --------------------------------------------------------------------------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| [**Export**](https://github.com/Sn0wAlice/Rowdeo/wiki/Export-Rows)          | A table, results or a query to CSV, Excel, JSON, Parquet, Markdown, `INSERT` or a web page that works offline. Millions of rows are fine.                             |
| [**Import**](https://github.com/Sn0wAlice/Rowdeo/wiki/Import-Rows)          | A CSV, Excel, Parquet, Avro or Arrow file, or a table of another server, into a new table or one that exists.                                                         |
| [**Copy**](https://github.com/Sn0wAlice/Rowdeo/wiki/Copy-Rows)              | Cells, rows or columns as CSV, JSON, Markdown, HTML, XML, `INSERT`, `UPDATE` or an `IN` list.                                                                         |
| [**Compare**](https://github.com/Sn0wAlice/Rowdeo/wiki/Compare-Tables)      | Two tables or two queries, even on two different databases, then review the SQL that makes one like the other.                                                        |
| [**Join or stack**](https://github.com/Sn0wAlice/Rowdeo/wiki/Join-or-Stack) | Tables, queries and files together without writing SQL, even from different databases.                                                                                |
| [**Back up**](https://github.com/Sn0wAlice/Rowdeo/wiki/Backups)             | SQLite, PocketBase, DuckDB and PostgreSQL, and restore into a new database. MySQL and MariaDB: back up only. PostgreSQL, MySQL and MariaDB need their official tools. |
| [**Listen**](https://github.com/Sn0wAlice/Rowdeo/wiki/Live-Messages)        | To the messages that `NOTIFY` sends in PostgreSQL and TimescaleDB, as they come.                                                                                      |

## Databases

| Family                                                                  | Works with                                                                                                                                         |
| ----------------------------------------------------------------------- | -------------------------------------------------------------------------------------------------------------------------------------------------- |
| [PostgreSQL](https://github.com/Sn0wAlice/Rowdeo/wiki/PostgreSQL)       | PostgreSQL, [TimescaleDB, CockroachDB, YugabyteDB, Greenplum, RisingWave, QuestDB, H2](https://github.com/Sn0wAlice/Rowdeo/wiki/PostgreSQL-Family) |
| [MySQL](https://github.com/Sn0wAlice/Rowdeo/wiki/MySQL)                 | MySQL, MariaDB, TiDB, SingleStore, Apache Doris, StarRocks                                                                                         |
| [SQL Server](https://github.com/Sn0wAlice/Rowdeo/wiki/SQL-Server)       | SQL Server                                                                                                                                         |
| [ClickHouse](https://github.com/Sn0wAlice/Rowdeo/wiki/ClickHouse)       | ClickHouse                                                                                                                                         |
| [MongoDB](https://github.com/Sn0wAlice/Rowdeo/wiki/MongoDB)             | MongoDB, Percona Server for MongoDB                                                                                                                |
| [SQLite](https://github.com/Sn0wAlice/Rowdeo/wiki/SQLite)               | SQLite, PocketBase, libSQL                                                                                                                         |
| [Cloudflare D1](https://github.com/Sn0wAlice/Rowdeo/wiki/Cloudflare-D1) | Cloudflare D1                                                                                                                                      |
| [DuckDB](https://github.com/Sn0wAlice/Rowdeo/wiki/DuckDB)               | DuckDB, and CSV, Parquet, Excel, Avro and Arrow files                                                                                              |

Each one only shows what it can really do, so a feature above may be missing on some of them. [What each database allows](https://github.com/Sn0wAlice/Rowdeo/wiki#databases)

## Safe by default

- **Read-only unless you say otherwise.** The database enforces it. Some cannot (libSQL, TiDB, SingleStore, Doris, StarRocks, RisingWave, QuestDB, H2, and CSV or Parquet files), so their connections are always marked read-write.
- **Writing is always visible.** Connections that can write are marked `RW`, and their tables and results say **Read-write**.
- **Passwords stay secret.** They are kept in your system's secret storage, never in the settings.
- **TLS certificates are checked.** Turning encryption off is a choice you make for each connection.
- **No telemetry.** Rowdeo talks to your databases and to nothing else.
- **Off in workspaces you have not trusted.**

[What Rowdeo guarantees, and what it cannot](https://github.com/Sn0wAlice/Rowdeo/wiki/Security)

## Credits

Interface icons: [Codicons](https://github.com/microsoft/vscode-codicons) by Microsoft, under [CC BY 4.0](https://creativecommons.org/licenses/by/4.0/). Markdown is read by [marked](https://github.com/markedjs/marked), under the MIT license, which is in the `licenses` folder with those of DuckDB and of the Rust libraries. The names of the databases are trademarks of their owners.
