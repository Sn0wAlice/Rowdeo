# Shortcuts and settings

## In a SQL file

| Key | Action |
| --- | --- |
| `Cmd+Alt+Enter`, `Ctrl+Alt+Enter` | Run the file, or the selection |
| `Ctrl+Space` | Show the [suggestions](Run-Queries#suggestions) |

Change them in the Keyboard Shortcuts of VS Code: the command that runs is `rowdeo.runQuery`.

## In a grid

| Key | Action |
| --- | --- |
| Arrows | Move from cell to cell |
| `Cmd` or `Ctrl` with `↑` `↓` | First or last loaded row |
| `Page Up`, `Page Down` | One screen up or down |
| `Home`, `End` | First or last column |
| `Cmd+C`, `Ctrl+C` | Copy the value of the cell |
| `Space` | Show the whole value on the side |
| `Escape` | Close the side panel |
| `Enter`, `F2` | Edit the cell, or show its value when it cannot be edited |

While editing a cell:

| Key | Action |
| --- | --- |
| `Enter` | Keep the change |
| `Tab`, `Shift+Tab` | Keep it and move to the next or previous cell |
| `Shift+Enter` | Line break |
| `Escape` | Drop the change |

In the full chart of [Explore](Explore-Tables), the arrow keys, `Home` and `End` move between the bars, and `Enter` keeps the rows of one.

In a table tab, `Cmd+Z` or `Ctrl+Z` undoes a change, and with `Shift` does it again.

## Commands

From the command palette: **Rowdeo: Add Connection**, **New Query**, **Refresh** and **Cancel Query**. In a SQL file, also **Run Query** and **Select Connection for This File**.

## Settings

| Setting | Default | What it does |
| --- | --- | --- |
| `rowdeo.results.maxRows` | `1000000` | Rows loaded before the results pause and ask whether to continue. At least 1,000. |
