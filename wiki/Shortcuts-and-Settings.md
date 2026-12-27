# Shortcuts and settings

## In a SQL file

| Key | Action |
| --- | --- |
| `Cmd+Alt+Enter`, `Ctrl+Alt+Enter` | Run the file, or the selection |
| `Ctrl+Space` | Show the [suggestions](Run-Queries#suggestions) |

Change them in the Keyboard Shortcuts of VS Code: the command that runs is `rowdeo.runQuery`, and the one that copies from a grid is `rowdeo.copyAs`.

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
| `Space` | Show the whole value on the side |
| `Shift+Enter` | Open the [row panel](Row-Panel) and go to the field of the cell |
| `Escape` | Close the side panel, or go back to one cell |
| `Alt+↓` | In a table tab, [filter the column](Filters) |
| `F12` | In a table tab, go to the [related rows](Follow-Relations) |
| `Enter`, `F2` | Edit the cell, or show its value when it cannot be edited |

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

In a table tab, `Cmd+Z` or `Ctrl+Z` undoes a change, and with `Shift` does it again.

## Commands

From the command palette: **Rowdeo: Add Connection**, **New Query**, **Refresh**, **Cancel Query** and [**Clear the Results of All Documents**](Documents#the-last-results-stay). In a SQL file, also **Run Query**, [**Export Query to File…**](Export-Rows) and **Select Connection for This File**.

## Settings

| Setting | Default | What it does |
| --- | --- | --- |
| `rowdeo.results.maxRows` | `1000000` | Rows loaded before the results pause and ask whether to continue. At least 1,000. |
