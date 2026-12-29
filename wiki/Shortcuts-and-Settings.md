# Shortcuts and settings

## In a SQL file

| Key | Action |
| --- | --- |
| `Cmd+Alt+Enter`, `Ctrl+Alt+Enter` | Run the file, or the selection |
| `Ctrl+Space` | Show the [suggestions](Run-Queries#suggestions) |
| `Shift+Alt+F`, `Ctrl+Shift+I` on Linux | [Format](Run-Queries#format) the file |
| `Cmd+K Cmd+F`, `Ctrl+K Ctrl+F` | Format the selected statements |
| `F12`, `Alt+F12` | [Go to the definition](Run-Queries#go-to-a-definition) of a table or an alias, or peek at it |

Change them in the Keyboard Shortcuts of VS Code: the command that runs is `rowdeo.runQuery`, and those of a grid are `rowdeo.copyAs` and `rowdeo.goToColumn`.

## In a document

| Key | Action |
| --- | --- |
| `Cmd+K V`, `Ctrl+K V` | Open the preview of a [`.rdeo` file](Documents) to the side |

## In a grid

| Key | Action |
| --- | --- |
| Arrows | Move from cell to cell |
| `Cmd` or `Ctrl` with `↑` `↓` | First or last loaded row |
| `Page Up`, `Page Down` | One screen up or down |
| `Home`, `End` | First or last column |
| `Shift` with any of these | Select from the current cell to there |
| `Shift+Space`, `Ctrl+Space` | Select the whole row, the whole column |
| `Cmd+A`, `Ctrl+A` | Select everything loaded |
| `Cmd+C`, `Ctrl+C` | Copy the selection |
| `Cmd+Shift+C`, `Ctrl+Shift+C` | [Copy it as](Copy-Rows) CSV, JSON, SQL… |
| `Ctrl+G`, on macOS too | [Go to a column](Browse-Tables#go-to-a-column) |
| `Space` | Show the whole value on the side |
| `Shift+Enter` | Open the [row panel](Row-Panel) and go to the field of the cell |
| `Escape` | Close the side panel, or go back to one cell |
| `Alt+↓` | In a table tab, [filter the column](Filters) |
| `F12` | In a table tab, go to the [related rows](Follow-Relations) |
| `Enter`, `F2` | Edit the cell, or show its value when it cannot be edited |
| Any character | In a table tab, [replace the value](Edit-Rows#make-changes) of the cell |
| `Delete` | In a table tab, set the selected cells to `NULL` |
| `Cmd+V`, `Ctrl+V` | In a table tab, [paste](Edit-Rows#paste-several-cells) from the selected cell |

When the grid is [transposed](Browse-Tables#transpose), the keys follow what you see: `↑` `↓` go from column to column, `Home` and `End` to the first and last loaded row.

While editing a cell:

| Key | Action |
| --- | --- |
| `Enter` | Keep the change |
| `Tab`, `Shift+Tab` | Keep it and move to the next or previous cell |
| `Shift+Enter` | Line break |
| `Escape` | Drop the change |

In the [row panel](Row-Panel):

| Key | Action |
| --- | --- |
| `Alt+↑`, `Alt+↓` | Previous or next row, in the same field |
| `Tab`, `Shift+Tab` | Keep the change and move to the next or previous field |
| `Enter` | Keep the change |
| `Shift+Enter` | Line break |
| `Escape` | Drop what was typed, or go back to the grid |

In the full chart of [Explore](Explore-Tables), the arrow keys, `Home` and `End` move between the bars, and `Enter` keeps the rows of one.

In a [chart](Charts), the arrow keys, `Page Up`, `Page Down`, `Home` and `End` move from value to value. In a [pivot table](Pivot-Tables#build-the-table), the arrow keys move a column, and `Delete` removes it.

In an [execution plan](Execution-Plans#read-the-tree), the arrow keys, `Home` and `End` move in the tree of steps, and `Enter` opens or closes one.

In a table tab, `Cmd+Z` or `Ctrl+Z` undoes a change, and with `Shift` does it again.

## Commands

From the command palette: **Rowdeo: Add Connection**, **New Query**, [**Go to Table or Routine…**](Browse-Tables#go-to-a-table), **Refresh**, **Cancel Query**, [**Choose Grid Buttons…**](Browse-Tables#choose-the-buttons), [**Clear the Results of All Documents**](Documents#the-last-results-stay) and [**Clear History…**](History-and-Library#turn-it-off-or-clear-it). In a SQL file, also **Run Query**, [**Show Estimated Plan**, **Run and Measure Plan…**](Execution-Plans), [**Export Query to File…**](Export-Rows), [**Select Connection and Database for This File**](Run-Queries#which-connection-and-database), [**Save Query to Library…**](History-and-Library#the-library), [**Keep Query as Draft**](History-and-Library#the-library) and [**Turn Auto-Commit On or Off**](Run-Queries#transactions). While a transaction is open, also **Commit** and **Roll Back**.

## Settings

| Setting | Default | What it does |
| --- | --- | --- |
| `rowdeo.results.maxRows` | `1000000` | Rows loaded before the results pause and ask whether to continue. At least 1,000. |
| `rowdeo.grid.hiddenButtons` | `[]` | [Buttons](Browse-Tables#choose-the-buttons) that the grids of results and tables do not show. |
| `rowdeo.history.enabled` | `true` | Keeps the queries you run in the [history](History-and-Library), on this computer only. Turning it off does not clear it. A project cannot change it. |
| `rowdeo.postgres.toolsFolder` | empty | Full path of the folder that holds `pg_dump` and `pg_restore`, to [back up PostgreSQL](Backups#postgresql). Empty to look in the usual places. Only your own settings count, not those of a project. |
| `rowdeo.mysql.toolsFolder` | empty | The same for `mysqldump`, to [back up MySQL](Backups#mysql-and-mariadb). |
| `rowdeo.mariadb.toolsFolder` | empty | The same for `mariadb-dump`, to [back up MariaDB](Backups#mysql-and-mariadb). |
