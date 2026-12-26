# Edit rows

Editing works in the [table tab](Browse-Tables#the-table-tab) of a [read-write connection](Connections#read-only-and-read-write). Nothing is written until you have seen the SQL and confirmed it.

## Make changes

| To | Do |
| --- | --- |
| Change a value | Double-click the cell, or press `Enter`. `Enter` keeps the change, `Escape` drops it, `Shift+Enter` adds a line break. |
| Write `NULL` | **Set NULL**. An empty cell is an empty text, not `NULL`. |
| Add a row | **Add Row**. The cells you leave on `DEFAULT` are filled by the server. |
| Copy a row | **Duplicate Row**. Identity and generated columns, and keys with a default, get new values. |
| Delete a row | **Delete Row**. The same button restores it. |
| Go back | **Undo** and **Redo**, or **Discard** to drop everything. |

Changes wait in the tab, which gets a dot next to its name. While there are any, sorting, filtering and refreshing are held back, since they would lose them.

> Closing the tab loses unsaved changes without asking.

## Review and save

**Review Changes** shows the SQL. **Save Changes** runs those same changes, with your values sent as parameters rather than pasted in the text.

## What each database allows

| | PostgreSQL | ClickHouse | SQLite, PocketBase, libSQL |
| --- | --- | --- | --- |
| Add rows | yes | yes | yes |
| Change and delete rows | with a primary key | no | yes |
| If something fails | nothing is written | rows written before the failure stay | nothing is written |

Without a primary key, a row cannot be told from its duplicates, so Rowdeo does not offer to change it. SQLite [numbers its rows itself](SQLite#editing), so it does not need one. Views cannot be edited.

## If the row changed meanwhile

On PostgreSQL and SQLite, Rowdeo checks that each row is still as you loaded it. If someone changed or deleted it since, nothing is written and Rowdeo tells you. Refresh to see it as it is now.
