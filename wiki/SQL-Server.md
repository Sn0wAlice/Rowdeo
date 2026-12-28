# SQL Server

| | |
| --- | --- |
| Port | 1433, with or without encryption |
| Edit rows | add, and with a primary key change and delete |
| Read-only | enforced by the server |
| Tested on | 2022 |

Sign in with a SQL Server login. Windows and Microsoft Entra accounts are not supported.

A named instance (`server\instance`) has a port of its own: type that port, not the name of the instance.

## Encryption

With TLS, the certificate must be one that your system trusts, for the host name you typed. **A new SQL Server has none**: it makes a certificate for itself, which anybody could imitate, and Rowdeo refuses it. Install a certificate on the server, or, on your own machine, set **Encryption** to **None**.

With **None**, only the sign-in is encrypted, without checking who answers. Queries and rows travel in clear. A server that insists on encryption refuses the connection.

## Read-only

SQL Server has no read-only sessions. Rowdeo asks it to open each statement as a read-only cursor, and the server refuses anything else than reading: writes, whether direct, in a procedure or in dynamic SQL, `COMMIT` and changes of settings.

The price is that a read-only connection runs one `SELECT` at a time, or a procedure made of a single `SELECT`. To query another database, [choose it for the file](Run-Queries#which-connection-and-database). For `DECLARE`, `USE`, temporary tables, `FOR XML`, `FOR JSON` and longer procedures, use a read-write connection.

This protects your data, not the whole server. **A `SELECT` can call a function that acts outside of it**, through a linked server, an extended procedure or .NET code, if your account may use one. Use an account with few rights on a server that matters.

## Exploring

[Explore](Explore-Tables) reads the whole table up to 200,000 rows and 512 MB. Beyond, it reads a sample of about 100,000 rows. The sample is made of whole pages of the table, so rows that were written together come together. Of a view, it reads the first 100,000 rows that the server returns.

## Editing

- **All or nothing.** If one change fails, none is written.
- Before it changes a row, Rowdeo locks it and checks that every column still has the value you loaded. A lock held by someone else is waited for 10 seconds.
- A value the server would store differently is refused: a text that is too long, `1.239` in a `decimal(10, 2)`, a character that a `varchar` cannot hold.
- `datetime` counts in steps of 3 milliseconds: `12:30:00.995` is refused, `12:30:00.997` is not.
- `sql_variant` columns and types written in .NET can be read but not changed.

## SQL files

`GO` alone on its line separates batches, as in `sqlcmd` and Management Studio. `GO 5` runs a batch five times.

Inside a batch, `;` separates statements too, so each has its own result and an error says which one failed. A batch that declares variables, creates a procedure or has `BEGIN ... END` blocks only makes sense whole: it is sent in one piece, and a variable lasts until the next `GO`.

## Known limits

- The commands of `sqlcmd`, such as `:setvar` and `:r`, are not supported.
- What `PRINT` writes is not shown.
- Azure SQL has not been tested. A server that sends its clients to another address is not followed.
