# Run queries

`Cmd+Alt+Enter` on macOS, or `Ctrl+Alt+Enter` elsewhere, runs the whole SQL file. With a selection, only the selection runs. The play button of the editor does the same.

## Which connection

Each file remembers its connection in the workspace. The status bar shows it; click there to choose another one.

## Several statements

Separate them with `;`. They run in order, and a list above the grid switches from one result to another. If one fails, the following ones do not run.

A run has a server connection of its own:

- a `SET`, a temporary table or a `BEGIN` holds for the statements that follow in the same run, not for the next run;
- without a transaction, the statements before a failure have already taken effect;
- on PostgreSQL, a transaction left open when the run ends is rolled back.

One run at a time: starting another asks whether to cancel the first.

## Big results

Rows arrive in batches, and the grid only draws the ones you see. After a million rows, loading pauses and asks whether to continue. [`rowdeo.results.maxRows`](Shortcuts-and-Settings#settings) changes that limit.

Scrolling is free, but loaded rows stay in memory. For a large table, a `LIMIT` or the [table tab](Browse-Tables) is easier on your machine.

## Cancel

**Cancel**, in the results or in the command palette, stops the query on the server too, not only the wait for it.
