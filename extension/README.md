# Rowdeo

Rope in your data. Browse and query PostgreSQL, MySQL, MariaDB, ClickHouse, SQLite and more without leaving VS Code.

Rowdeo is in beta.

## Get started

1. Open the Rowdeo view in the activity bar and choose **Add Connection**.
2. Fill in the form, then **Test Connection** and **Save**.
3. Open a `.sql` file and press `Cmd+Alt+Enter` on macOS, or `Ctrl+Alt+Enter` elsewhere. Rowdeo asks which connection to use the first time.

## What it does

- **Documents.** Write Markdown in a `.rdeo` file, with blocks that hold a query: they become bars, lines, donuts, activity calendars and more when you run them. The last results stay on your computer, never in the file.
- **Connect.** PostgreSQL, TimescaleDB, CockroachDB, YugabyteDB, Greenplum, RisingWave, QuestDB, H2, MySQL, MariaDB, TiDB, SingleStore, Apache Doris, StarRocks, SQL Server, ClickHouse, MongoDB, SQLite, PocketBase, libSQL and DuckDB. CSV, Parquet, Excel, Avro and Arrow files too.
- **Browse.** Databases, schemas, tables, views and columns, in a tree.
- **Look.** Click a table to see its rows. Filter a column by value or by period, write your own `WHERE`, save the filters you use often, sort by a column, search what is loaded; more rows load as you scroll.
- **History and library.** Find and rerun what you ran, keep your queries in folders and your tables at hand. All of it stays on your computer.
- **Search.** Find a value, or the name of a table or column, in a whole connection. Each table has 10 seconds, and you see what was not read.
- **Follow.** Go from a row to the ones it is linked to, in both directions. Links that no foreign key declares are guessed from the names, and shown as guesses.
- **Explore.** See a table as a dashboard: totals, a chart per column and what stands out. Click a value to filter by it.
- **Edit.** On a read-write connection, double-click a cell to change it. Add, duplicate or delete rows, undo what you regret, then review the SQL before anything is written. Most databases save all the changes or none, and need a primary key to update and delete. [What each one allows](https://github.com/Sn0wAlice/Rowdeo/wiki/Edit-Rows#what-each-database-allows) is in the documentation.
- **Read one row.** Open it on the side of the grid as a form or as JSON, and go from row to row with the keyboard. Where you can edit, change it there, or give several rows the same value at once. Points and shapes are drawn on a grid of latitudes and longitudes, without anything from the Internet.
- **Format.** Show a column as amounts, percentages, links, indented JSON, UUID or hexadecimal. Only the display changes: copies, edits and exports keep the exact values.
- **Query.** Run a whole `.sql` file or just the selection. Several statements give several results.
- **Execution plans.** See how the server runs a statement as a tree, with the heaviest step in words. The estimate does not run the statement; measuring it does, and Rowdeo asks first where it could write. PostgreSQL, MySQL, MariaDB, DuckDB, and estimates only for ClickHouse, SQLite and TiDB.
- **Complete.** Tables, columns, keywords and enum values are suggested as you type.
- **Read SQL.** Format a file or a selection: only spaces and line breaks change. `F12` goes to an alias, or to the statements that make a table or a view.
- **Make the grid yours.** Go to a column by its name, show rows as columns to compare them, and hide the buttons you never use. A click on a table opens a preview, and the next one takes its place.
- **Handle big results.** Rows load in batches and the grid only draws what you see. Loading pauses after a million rows; change that with `rowdeo.results.maxRows`.
- **Copy.** Select cells, rows or columns and copy them as CSV, JSON, Markdown, HTML, XML, `INSERT`, `UPDATE` or an `IN` list, in the SQL of your database.
- **Charts.** Draw bars, lines, areas, pies or points from any table, any result or the cells you selected. The chart always says which rows it shows, and the values you read keep every digit.
- **Pivot tables.** Group, cross and add up the rows of any table or result, by drag and drop or with the keyboard, then draw them. Sums of decimals and big integers are exact.
- **Listen.** Watch the messages that `NOTIFY` sends in PostgreSQL and TimescaleDB, as they come.
- **Export.** Write a table, results or a query straight to CSV, Excel, JSON, Parquet, Markdown, `INSERT` or a web page to search and sort offline. Millions of rows are fine, and a cancelled export leaves no half file.
- **Import.** Read a CSV, Excel, Parquet, Avro or Arrow file, or a table of another server, into a table that exists or a new one. Types are guessed, you review the SQL, and a refused row leaves nothing behind where the database can undo.
- **Compare.** See what differs between two tables or two queries, even on two different databases, then review the SQL that makes one like the other.
- **Build a query.** Join tables with the mouse or the keyboard, pick columns, conditions and totals, and watch the SQL write itself. Run it, or open it in the editor.
- **Join or stack.** Put the rows of tables, queries and files together without writing SQL, even when they come from different databases, then chart or export the result.
- **Back up.** Copy a SQLite, PocketBase, DuckDB or PostgreSQL database into a new file and restore it later. You see what the backup holds and leaves out, and no existing file or database is ever written over. PostgreSQL needs its official tools, `pg_dump` and `pg_restore`. MySQL and MariaDB can be backed up with theirs, but not restored.
- **Stop for real.** Cancelling a query stops it on the server too.
- **Keep every digit.** Big integers, decimals and dates are shown without losing precision.

## Safe by default

- Connections are read-only unless you say otherwise. The database enforces it. Some cannot (libSQL, TiDB, SingleStore, Doris, StarRocks, RisingWave, QuestDB, H2, and CSV or Parquet files), so their connections are always marked read-write.
- Connections that can write are marked `RW`, and their tables and results say **Read-write**.
- Passwords are kept in your system's secret storage, never in the settings.
- TLS certificates are checked. Turning encryption off is a choice you make for each connection.
- No telemetry.
- Rowdeo stays off in workspaces you have not trusted.

## Credits

Interface icons: [Codicons](https://github.com/microsoft/vscode-codicons) by Microsoft, under [CC BY 4.0](https://creativecommons.org/licenses/by/4.0/). Markdown is read by [marked](https://github.com/markedjs/marked), under the MIT license, which is in the `licenses` folder with those of DuckDB and of the Rust libraries.
