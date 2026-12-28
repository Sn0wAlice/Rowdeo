# Actions on tables

Right click a table or a view in the tree to rename it, empty it, drop it, or write a script from it. To change its columns, keys or indexes, see [Edit the structure of a table](Edit-Structure).

**Rename…**, **Empty…** and **Drop…** need a [read-write](Connections#read-only-and-read-write) connection. On a read-only one, they are not in the menu.

## You review the statement first

Rowdeo shows the exact statement with the name of the table, its connection and its size, what else changes, and what stops working. Nothing runs until you confirm, and what runs is that same statement. If somebody changed the table since you opened the question, Rowdeo refuses: refresh the tree and look again. New rows are not a change.

| | What it does |
| --- | --- |
| **Rename…** | Gives it another name, in the same place. |
| **Empty…** | Deletes every row, and keeps the table. |
| **Drop…** | Deletes the table with its rows, or the view. |

Emptying and dropping cannot be undone. [Back up](Backups) or [export](Export-Rows) what you may need.

Rowdeo never adds `CASCADE`: it acts on one table or view, not on what depends on it. Where the database would refuse, you see its message and nothing is done.

If somebody else is using the table, most servers wait: after 10 seconds, Rowdeo gives up and nothing is done.

## What each database does

| | Rename | Empty | Drop |
| --- | --- | --- | --- |
| PostgreSQL | Tables, views, materialized views. Views follow. | `TRUNCATE`, refused if a foreign key of another table refers to it. | Refused if a view or a foreign key depends on it. |
| MySQL, MariaDB | Tables and views. Views that use the old name break. | `TRUNCATE`: automatic numbers start again. Refused if a foreign key refers to it. | Refused if a foreign key refers to it. Views that use it break. |
| SQL Server | Tables. Views and procedures that use the old name break. | `TRUNCATE`: identity columns start again. Refused if a foreign key refers to it. | Refused if a foreign key refers to it. |
| ClickHouse | Tables, views, materialized views. A materialized view that reads the table gets no new rows, without an error. | `TRUNCATE`. Materialized views keep their rows. | Nothing is checked. |
| SQLite, libSQL, Cloudflare D1 | Tables. Views and foreign keys follow. | `DELETE`: triggers run. | Views that use it break. |
| DuckDB | Tables and views. Refused if an index or a foreign key depends on it. | `TRUNCATE`, refused if rows refer to it. | Refused if a foreign key refers to it. Views that use it break. |
| MongoDB, Percona | Collections. Views that use the old name become empty. | `deleteMany({})`: indexes stay. After an error, what was deleted stays deleted. | Nothing is checked. |

On SQLite, deleting rows can delete or change those of other tables, when a foreign key says `ON DELETE CASCADE`, `SET NULL` or `SET DEFAULT`. Rowdeo refuses to empty or drop such a table, and names the others.

The other databases have no such actions in Rowdeo yet: write the statement in the editor.

## Generate a script

**Generate Script…** opens a statement in the editor, on the same connection. Nothing runs. It works on a read-only connection too.

- **CREATE**: the statements that make the table or the view.
- **SELECT**: every column by its name.
- **INSERT**, **UPDATE**, **DELETE**: with a [parameter](Run-Queries) for each value. `UPDATE` and `DELETE` are only there for a table with a primary key, which goes in their `WHERE`. Where Rowdeo has no parameters, a comment with the type holds the place of each value.

On MongoDB, you get the statements that make the collection or the view.

## Limits

- Tabs that are open, [favorites](History-and-Library) and saved filters keep the old name after a rename.
- An action cannot be cancelled once it has started.
- Between the last check and the statement, there are a few milliseconds in which Rowdeo would not see a change.
- These statements are not in the [history](History-and-Library).
