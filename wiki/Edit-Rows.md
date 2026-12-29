# Edit rows

Editing works in the [table tab](Browse-Tables#the-table-tab) of a [read-write connection](Connections#read-only-and-read-write). Nothing is written until you have seen the SQL and confirmed it.

## Make changes

| To | Do |
| --- | --- |
| Change a value | Double-click the cell, or press `Enter`. `Enter` keeps the change, `Escape` drops it, `Shift+Enter` adds a line break. |
| Replace a value | Select the cell and type. |
| Paste | Select a cell and press `Cmd+V`, or `Ctrl+V`: see [below](#paste-several-cells). |
| Change a row in a form | **Row**, or `Shift+Enter`: see [the row panel](Row-Panel#edit). |
| Set a value on several rows | Select them, open **Row** and fill in the column. |
| Write `NULL` | **Set NULL**, or `Delete` for all the selected cells. An empty cell is an empty text, not `NULL`. On MongoDB, *missing* is a field that the document does not have. |
| Add a row | **Add Row**. The cells you leave on `DEFAULT` are filled by the server. |
| Copy a row | **Duplicate Row**. Identity and generated columns, and keys with a default, get new values. |
| Delete a row | **Delete Row**. The same button restores it. |
| Go back | **Undo** and **Redo**, or **Discard** to drop everything. |

A right click on a cell also has **Paste**, **Set NULL**, **Duplicate Row** and **Delete Row**.

### Paste several cells

Cells from a spreadsheet or another grid fill the table from the selected cell. From a new row, the rows that are missing are added. One value alone fills every selected cell.

When the cells do not fit, or one of them cannot be edited, nothing is pasted. An empty cell of a spreadsheet is pasted as an empty text, while a `NULL` copied from Rowdeo stays `NULL`.

A text of several lines is cut into rows. To keep it in one cell, open the cell with `Enter` before you paste.

Changes wait in the tab, which gets a dot next to its name. While there are any, sorting, filtering and refreshing are held back, since they would lose them.

If you close the tab with unsaved changes, Rowdeo offers to reopen it with them. A change is only put back if its row is still as you loaded it, and Rowdeo says how many are not.

> Quitting VS Code or reloading its window loses them without asking.

## Review and save

**Review Changes** shows where the changes go, each value before and after, then the SQL. **Save Changes** runs those same changes, with your values sent as parameters rather than pasted in the text.

If something fails where changes are not all or nothing, Rowdeo says what was written. New rows that were not stay in the tab. The other rows are read again, so changes to them that were not written must be made again.

![Three changes to a table, and the SQL to review before saving them](images/edit.webp)

## What each database allows

| Database | Add rows | Change and delete rows | If something fails |
| --- | --- | --- | --- |
| PostgreSQL, TimescaleDB, CockroachDB, YugabyteDB, Greenplum | yes | with a primary key | nothing is written |
| MySQL, MariaDB, TiDB, SingleStore | yes | with a primary key | nothing is written, if the table [has transactions](MySQL#editing) |
| Apache Doris | yes | on `UNIQUE KEY` tables | rows written before the failure stay |
| SQL Server | yes | with a primary key | nothing is written |
| SQLite, PocketBase, libSQL, Cloudflare D1 | yes | yes | nothing is written |
| DuckDB | yes | yes | nothing is written |
| ClickHouse | yes | no | rows written before the failure stay |
| MongoDB, Percona Server for MongoDB | yes, except in views | [most values](MongoDB#editing), except in time series | nothing is written on a replica set. On a server alone, what was written before the failure stays |
| RisingWave, QuestDB, H2, StarRocks | no | no | |

On the last line, the table tab only reads. [PostgreSQL's cousins](PostgreSQL-Family) and [MySQL's](MySQL#editing) have the reasons.

Without a primary key, a row cannot be told from its duplicates, so Rowdeo does not offer to change it. SQLite and DuckDB [number their rows themselves](SQLite#editing), so they do not need one. Views cannot be edited.

## If the row changed meanwhile

Wherever rows can be changed, Rowdeo checks that each row is still as you loaded it. If someone changed or deleted it since, that change is not written and Rowdeo tells you. Refresh to see it as it is now.
