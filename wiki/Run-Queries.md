# Run queries

`Cmd+Alt+Enter` on macOS, or `Ctrl+Alt+Enter` elsewhere, runs the whole SQL file. With a selection, only the selection runs. The play button of the editor does the same.

## Which connection

Each file remembers its connection in the workspace. The status bar shows it; click there to choose another one.

## Suggestions

While you type, Rowdeo suggests what the database of the file holds:

- tables, views and schemas after `FROM`, `JOIN`, `UPDATE` or `INTO`;
- columns of the tables the statement names, or of one of them after its name or alias and a dot;
- the values of an enum after `=` or inside `IN (...)`, on PostgreSQL, MySQL, MariaDB, TiDB and ClickHouse: type a quote to see them;
- the common keywords and functions of SQL, not those of one database only.

Names that need quotes get them. `Ctrl+Space` shows the list again.

Typing never opens a connection. Choosing one for the file does, and so does running it; until then, only keywords are suggested. A table created a moment ago can take a minute to show up: **Refresh** in the Connections view makes it immediate.

## Several statements

Separate them with `;`, or with `GO` [on SQL Server](SQL-Server#sql-files). They run in order, and a list above the grid switches from one result to another. If one fails, the following ones do not run.

A run has a server connection of its own:

- a `SET`, a temporary table or a `BEGIN` holds for the statements that follow in the same run, not for the next run;
- without a transaction, the statements before a failure have already taken effect;
- on PostgreSQL, a transaction left open when the run ends is rolled back.

One run at a time: starting another asks whether to cancel the first.

## Big results

Rows arrive in batches, and the grid only draws the ones you see. After a million rows, loading pauses and asks whether to continue. [`rowdeo.results.maxRows`](Shortcuts-and-Settings#settings) changes that limit.

Scrolling is free, but loaded rows stay in memory. For a large table, a `LIMIT` or the [table tab](Browse-Tables) is easier on your machine.

## One row at a time

**Row**, above the grid, shows the selected row [as a form or as JSON](Row-Panel). Handy when a result has more columns than your screen.

**Chart** draws the rows, or the selected cells, as [bars, lines, areas, a pie or points](Charts). **Pivot** groups and crosses them in a [pivot table](Pivot-Tables).

**Format…** shows the selected column [as amounts, percentages, links and more](Display-Formats).

The last three buttons go [to a column by its name](Browse-Tables#go-to-a-column), [turn the grid](Browse-Tables#transpose) and choose [which buttons you see](Browse-Tables#choose-the-buttons).

## Cancel

**Cancel**, in the results or in the command palette, stops the query on the server too, not only the wait for it.
