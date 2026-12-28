# Procedures and functions

The tree lists them under **Procedures** and **Functions**, below the tables of their schema or database. Click one to read its text. Right click it to run it or edit it.

## Run one

**Run…** opens a statement that calls it, in a new query on the same connection. Nothing runs yet: check it, then run it like [any other query](Run-Queries).

- On PostgreSQL, MySQL and MariaDB, Rowdeo asks for the value of each parameter, and sends it apart from the SQL.
- Elsewhere, a comment with the name of each parameter holds the place of its value. Write yours instead of `NULL`.
- Parameters with a default value are left out on PostgreSQL, and listed in a comment. SQL Server does not list its default values: take out the parameters you do not want to give.
- What a procedure gives back shows in the results.

**A procedure can write, and so can a function.** Rowdeo cannot tell from its text. On a [read-only](Security) connection, the server refuses the write, where it can.

## Edit one

**Edit…** needs a [read-write](Connections#read-only-and-read-write) connection. It opens the text in a new tab.

1. Change the text, and keep its name.
2. Choose **Review Changes…** at the top of the tab, or run it as you run a query. On the left is the text of the server, on the right all that will run.
3. Choose **Replace on the Server…**, the check mark at the top of the review, and confirm.

What runs is the right side, exactly. The old text is gone after that: keep a copy if you may need it.

### If somebody changed it meanwhile

Rowdeo reads the text again before the review, and again before it runs. If it is not the one you started from, nothing is done. **Compare** shows the new text next to yours: take what you need from it, then review again.

### What Rowdeo refuses

- A text that makes another procedure or function. To make a new one, write it in a new query.
- A text that the server hides from your account, or that is encrypted.

## What each database does

| | Edit |
| --- | --- |
| PostgreSQL | All or nothing. The owner and the privileges stay. The parameters keep their types, and the server refuses another type of result. |
| SQL Server | All or nothing, with `ALTER`. The permissions stay. |
| MariaDB | The old one stays if the server refuses the new one. The rights stay. |
| MySQL | **Not all or nothing.** MySQL cannot replace one: Rowdeo tries the new text under another name, drops the old one, then makes the new one. If the last step fails, Rowdeo puts the old one back. The rights given on this one alone are lost: give them again. |
| ClickHouse | Functions written in SQL, listed below the databases. The old one stays if the server refuses the new one. Only this server changes, unless you add `ON CLUSTER`. |
| DuckDB | Macros can be read and run, not edited: DuckDB does not say the default values of their parameters, and an edit would lose them. |

SQLite has none, and MongoDB has none that Rowdeo shows. The databases that speak the protocol of PostgreSQL or MySQL, such as CockroachDB or TiDB, are not checked yet.

## Limits

- Aggregates, window functions, triggers and what extensions bring are not listed. Neither are the procedures and functions in .NET of SQL Server.
- To drop one, write the statement in a query.
- Saved to a file, the text is a query like any other: running it no longer checks what changed.
- Closed and opened again, VS Code keeps your text, but Rowdeo no longer knows which version you started from. It shows the one of the server first.
- Between the last check and the statement, there are a few milliseconds in which Rowdeo would not see a change.
- These changes are not in the [history](History-and-Library).
