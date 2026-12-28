# Run queries

`Cmd+Alt+Enter` on macOS, or `Ctrl+Alt+Enter` elsewhere, runs the whole SQL file. With a selection, only the selection runs. The play button of the editor does the same.

On MongoDB, queries are [written as in its shell](MongoDB#queries). It has its own suggestions and definitions. Formatting and parameters are for SQL only.

## Which connection

Each file remembers its connection in the workspace. The status bar shows it; click there to choose another one. The file then takes the language of that connection, SQL or MongoDB.

## Suggestions

While you type, Rowdeo suggests what the database of the file holds:

- tables, views and schemas after `FROM`, `JOIN`, `UPDATE` or `INTO`;
- columns of the tables the statement names, or of one of them after its name or alias and a dot;
- the values of an enum after `=` or inside `IN (...)`, on PostgreSQL, MySQL, MariaDB, TiDB and ClickHouse: type a quote to see them;
- the common keywords and functions of SQL, not those of one database only.

Names that need quotes get them. `Ctrl+Space` shows the list again.

Typing never opens a connection. Choosing one for the file does, and so does running it; until then, only keywords are suggested. A table created a moment ago can take a minute to show up: **Refresh** in the Connections view makes it immediate.

## Format

**Format Document** (`Shift+Alt+F` on macOS and Windows, `Ctrl+Shift+I` on Linux) puts each clause on its line and breaks what is too long. **Format Selection** (`Cmd+K Cmd+F` or `Ctrl+K Ctrl+F`) does it for the statements that the selection touches. The indentation is the one of the editor.

Only spaces and line breaks change. The case, the quotes, the texts and the comments stay as you wrote them, and Rowdeo reads the result again before it touches the file: if anything but the spacing differs, the statement stays as it was.

- The file needs [its connection](#which-connection), since databases do not read SQL alike. It can be closed.
- Procedures, functions, triggers, `GRANT`, `COPY` and the scripts of SQL Server with variables are left alone. So is a statement with a missing quote or parenthesis.
- On MySQL, MariaDB, SQLite and their cousins, a column without a name is called like its expression, spaces included. In such a column, spaces do not change: `a+1` stays `a+1`.

## Go to a definition

`F12`, or `Cmd`+click on macOS and `Ctrl`+click elsewhere:

- on an alias, goes to where the query gives it;
- on a name of `WITH`, goes to its query;
- on a table or a view, opens the statements that make it, in a tab that cannot be edited. `F12` works there too.

`Alt+F12` shows them without leaving the file. Columns and functions have no definition yet: click a function [in the tree](Procedures-and-Functions).

Tables need the connection of the file to be open. As for suggestions, this never opens one.

| Database | Where the definition of a table comes from |
|---|---|
| MySQL, MariaDB, TiDB, ClickHouse, DuckDB | The server writes it |
| SQLite, libSQL, PocketBase, D1 | The text that made it, with its indexes and triggers |
| PostgreSQL | Rowdeo writes it from the catalog: columns, constraints, indexes, triggers. Comments, privileges, policies and other options are not in it |
| SQL Server | Rowdeo writes it from the catalog: columns, constraints, indexes. Triggers, permissions, partitions and other options are not in it |
| The others, data files | Not yet |

The query of a view always comes from the server.

## Several statements

Separate them with `;`, or with `GO` [on SQL Server](SQL-Server#sql-files). They run in order. If one fails, the following ones do not run.

The results then open on **Script**: one line per statement, with its line in the file, the rows it returned or affected, and its time. The top of the view says which statement is running, and how many rows the script affected so far. Click a line number to go there in the editor, or the number of rows to see them. The list above the grid does the same, and goes back to **Script**.

A run has a server connection of its own:

- a `SET`, a temporary table or a `BEGIN` holds for the statements that follow in the same run, not for the next run;
- without a transaction, the statements before a failure have already taken effect;
- a transaction left open when the run ends is rolled back. To keep one open from run to run, [turn auto-commit off](#transactions).

One run at a time: starting another asks whether to cancel the first.

## Transactions

By default, each statement is saved as soon as it runs. To decide yourself, click **Auto-commit** in the status bar: it becomes **Manual commit**. The choice is kept for the connection, for all its files.

The next query then opens a transaction, and the status bar shows **Transaction open**, whatever file you look at. The queries that follow run in the same transaction. **Commit** saves everything, **Roll Back** undoes everything.

- A `SELECT` opens a transaction too. What a transaction read or changed can stay locked for the others until it ends: do not leave one open for nothing.
- Only the SQL files of this connection, and their exports, see what is not saved yet. Table tabs, comparisons and suggestions do not, and the edits of a table tab are still saved when you click **Apply**.
- Cancelling a query rolls back its whole transaction. Rowdeo asks first when earlier runs are in it.
- `COMMIT` and `ROLLBACK` in your SQL work. A `BEGIN` while a transaction is open is refused, since MySQL would commit the first one.
- On MySQL, MariaDB and TiDB, statements like `CREATE`, `ALTER` or `DROP` commit what came before them. Rowdeo tells you when a statement ended the transaction.
- On PostgreSQL and DuckDB, an error can leave a transaction that only accepts a rollback. The status bar says **Transaction failed**, and **Commit** goes away.
- What PostgreSQL refuses in a transaction, like `VACUUM` or `CREATE DATABASE`, needs auto-commit on.

What was not committed is never saved:

| What happens | What becomes of the transaction |
|---|---|
| You disconnect, edit or delete the connection, or turn auto-commit on | Rowdeo asks: commit or roll back |
| The window closes, or VS Code stops | Rolled back. The next time this workspace opens, Rowdeo tells you |
| The connection is lost | Rolled back. Rowdeo sees it at your next query or commit |
| The connection is lost during the commit | Nobody can tell from here: Rowdeo says so, and you have to look at the data |

| Database | Manual commit |
|---|---|
| PostgreSQL, TimescaleDB, MySQL, MariaDB, TiDB, SQL Server, DuckDB | Yes |
| SQLite, PocketBase | Yes. Once a transaction has written, no other program can write in the file, PocketBase included |
| CockroachDB, YugabyteDB, Greenplum, SingleStore | Not checked yet, so not offered |
| libSQL | No: its server forgets a transaction after a few seconds |
| Cloudflare D1 | No: it refuses transactions |
| ClickHouse and the others | No |

A [read-only connection](Security) has nothing to commit, and keeps its protection as it is.

## Errors

**Go to Line**, next to an error, shows where the server found the mistake. Many errors have no place of their own, such as a division by zero: the button then goes to the start of the statement that failed.

## Parameters

Write `:name` where a value goes, and Rowdeo asks for it when the query runs:

```sql
SELECT * FROM orders WHERE customer_id = :customer AND created_at > :since
```

- Type the value without quotes. The button in the corner of the question stands for `NULL`.
- A name used several times is asked once, for the whole script.
- The value is sent apart from the SQL, so nothing in it can run. For the same reason it cannot replace the name of a table or a keyword.
- The next run suggests the last value. Rowdeo keeps it in memory only, until VS Code closes.
- `Escape` stops there: nothing has run.

`::type`, and a `:name` inside a text, a comment or a quoted name, are left alone.

| Database | How |
|---|---|
| PostgreSQL | `:name`. The server guesses the type from its place. When it cannot, or when one name goes to columns of different types, say it: `:name::int`. |
| MySQL, MariaDB, TiDB | `:name`. TiDB refuses one after `LIMIT`. |
| SQLite, libSQL, PocketBase, D1, DuckDB and data files | `:name` |
| ClickHouse | [Its own way](ClickHouse#parameters), with a type: `{name:UInt64}` |
| The others | Not yet: `:name` goes to the server as it is |

[Documents](Documents) do not ask for values.

## A forgotten `WHERE`

On a read-write connection, Rowdeo asks before it runs an `UPDATE` or a `DELETE` that has no `WHERE`, and shows the line of each one. Nothing of the script runs until you answer.

On MongoDB, it asks for an `updateMany` or a `deleteMany` with an empty filter, and for `$out` and `$merge`.

This is a help, not a protection. It reads the text of the query: it does not see what a function, a procedure or a `WHERE true` does. To be sure that nothing changes, use a [read-only connection](Security).

## Why it is slow

**Show Estimated Plan**, in the menu of the play button, shows [how the server would run the statement](Execution-Plans) without running it.

## Big results

Rows arrive in batches, and the grid only draws the ones you see. After a million rows, loading pauses and asks whether to continue. [`rowdeo.results.maxRows`](Shortcuts-and-Settings#settings) changes that limit.

Scrolling is free, but loaded rows stay in memory. For a large table, a `LIMIT` or the [table tab](Browse-Tables) is easier on your machine.

## One row at a time

**Row**, above the grid, shows the selected row [as a form or as JSON](Row-Panel). Handy when a result has more columns than your screen.

**Chart** draws the rows, or the selected cells, as [bars, lines, areas, a pie or points](Charts). **Pivot** groups and crosses them in a [pivot table](Pivot-Tables).

**Format…** shows the selected column [as amounts, percentages, links and more](Display-Formats).

The last three buttons go [to a column by its name](Browse-Tables#go-to-a-column), [turn the grid](Browse-Tables#transpose) and choose [which buttons you see](Browse-Tables#choose-the-buttons).

## Cancel

**Cancel**, in the results or in the command palette, stops the query on the server too, not only the wait for it. With auto-commit off, it also [rolls back the transaction](#transactions).
