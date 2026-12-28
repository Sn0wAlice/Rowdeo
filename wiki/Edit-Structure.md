# Edit the structure of a table

A form with the columns, the keys, the checks and the indexes of a table. Change what you want, read the SQL, then run it.

- **Edit Structure…**, in the menu of a table, changes it.
- **New Table…**, in the menu of the place that will hold it, makes one: a schema, a database, or the connection itself for SQLite and libSQL.

[Check Indexes…](Check-Indexes) opens this form too, with an index to drop or to add, and [Compare Structure With…](Compare-Structures) with what another schema has.

The first two need a [read-write](Connections#read-only-and-read-write) connection. On a read-only one, they are not in the menu.

## Fill in the form

- **Type**, **Default** and the condition of a check are SQL, written as your database does: a text needs its quotes, `'new'`. Rowdeo suggests a few types, and you can write any other. Each field holds one piece of SQL: a second statement or a comment is refused.
- **NULL** says whether the column can be empty.
- **Numbered** lets the server number the rows (`IDENTITY`, `AUTO_INCREMENT`).
- A renamed column keeps its values, and the keys and indexes of the form follow it. The condition of a check does not: it is your SQL.
- What the form cannot show, such as an index on an expression, appears as SQL. It can stay or go, not change.

**Discard Changes** reads the table again.

## Review, then apply

**Review Changes** shows every statement, in order, with what will be lost and what may stop working. Nothing runs until you confirm, and what runs is what you read. If the table changed since you opened it, Rowdeo refuses.

The review says which of the two applies:

- **All or nothing.** After an error, everything is as it was.
- **Not all or nothing.** The statements run one after the other. After an error, the page lists those that ran, and shows the table as it is now.

A dropped column takes its values with it, and a new type converts them: neither can be undone. [Back up](Backups) or [export](Export-Rows) what you may need.

Rowdeo never adds `CASCADE` to a `DROP`. If somebody else is using the table, most servers wait: after 10 seconds, Rowdeo gives up.

## What each database allows

| | All or nothing | Good to know |
| --- | --- | --- |
| PostgreSQL | Yes | A new type only works where PostgreSQL converts by itself: there is no `USING`. Partitions and tables that inherit their columns are refused. |
| SQL Server | Yes | Numbering is chosen when the column is made. A column that a key, a check or an index uses cannot change its type: remove them first. |
| MySQL, MariaDB | One `ALTER TABLE` is. Some changes need two. | The server may copy the whole table. |
| SQLite, libSQL | Yes | See below. |
| DuckDB | Yes | Keys and checks are only for a new table. The columns of a table with an index, or that a foreign key refers to, cannot change. |
| ClickHouse | One statement at a time | No foreign keys and no unique keys. The sorting key is only for a new table. Before a new type, Rowdeo checks every value, and refuses if one does not fit. |
| MongoDB, Percona | One command at a time | Collections have no declared columns: you edit the validation rule and the indexes. |

The other databases have no such form in Rowdeo yet: write the statement in the editor.

### SQLite makes the table again

SQLite can add, rename and drop a column in place. For anything else, such as a new type or a key, the table is made again: a new one, its rows copied, the old one dropped, the new one renamed, all in one transaction. You see every statement.

On a big table this takes long, nobody else can write in the file meanwhile, and it needs as much free space on the disk. Indexes and triggers are made again as they were. Before the end, Rowdeo checks that no foreign key is broken, and goes back if one is.

Rename columns on their own first: SQLite cannot do both at once. On libSQL, the server refuses if a view uses the table.

## Limits

- New columns go at the end.
- A computed column can be renamed or dropped, not added or changed.
- Two columns cannot swap their names in one go.
- Changes cannot be cancelled once they have started.
- Between the last check and the first statement, there are a few milliseconds in which Rowdeo would not see a change.
- These statements are not in the [history](History-and-Library).
