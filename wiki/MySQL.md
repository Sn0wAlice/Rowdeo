# MySQL, MariaDB and their cousins

| Database | Usual port | Edit rows | Read-only | Tested on |
| --- | --- | --- | --- | --- |
| MySQL | 3306 | add, and with a primary key change and delete | enforced by the server | 8.4, 9.7, 26.10 |
| MariaDB | 3306 | add, and with a primary key change and delete | enforced by the server | 11.4, 12.3 |
| TiDB | 4000 | add, and with a primary key change and delete | not possible: always read-write | 8.5 |
| SingleStore | 3306 | add, and with a primary key change and delete | not possible: always read-write | 10.10 |
| Apache Doris | 9030 | add; change and delete on `UNIQUE KEY` tables | not possible: always read-write | 4.1 |
| StarRocks | 9030 | no | not possible: always read-write | 4.1 |

Encryption uses the same port as plain text.

## Read-only

On MySQL and MariaDB, each statement runs inside a read-only XA transaction whose name only Rowdeo knows. The server refuses to write in it, and refuses to leave it, even from a procedure. A server that cannot do that, such as a Galera cluster, is refused in read-only.

This protects your data, not the whole server. **An administrator account can still run `SET GLOBAL`, `PURGE BINARY LOGS` or `SELECT ... INTO OUTFILE`**, which act outside transactions. Use an account with few rights on a server that matters.

TiDB, SingleStore, Doris and StarRocks accept a read-only transaction, then ignore it. Rowdeo cannot promise anything there, so their connections are always marked read-write.

## Exploring

[Explore](Explore-Tables) reads the whole table up to 200,000 rows and 512 MB. Beyond, and for views, it reads the first 100,000 rows, in the order of the primary key if there is one.

Without a primary key, SingleStore, Doris and StarRocks return any 100,000 rows, maybe not the same ones for each column.

## Editing

- **All or nothing** on MySQL, MariaDB, TiDB and SingleStore, as long as the table has transactions. With MyISAM, for example, the changes made before an error stay.
- Before it changes a row, Rowdeo locks it and checks that every column still has the value you loaded. A lock held by someone else is waited for 10 seconds.
- A value the server would store differently is refused: `1.5` in an `INT`, spaces at the end of a `CHAR`.

**Doris** has neither transactions across rows nor locks: the changes made before an error stay, and a change someone else makes in the milliseconds after the check is lost. Adding a row whose key exists is refused, since Doris would replace the other one.

**SingleStore** needs `data_conversion_compatibility_level` at 8.0 or more: below, it changes silently the values that do not fit. Tables with quotes or special characters in their name or their columns cannot be edited.

**StarRocks** only takes values inside the text of the SQL. To stay safe, Rowdeo does not edit its tables. Your own SQL can still write.

## Backups

Right click a MySQL or MariaDB database to [back it up](Backups#mysql-and-mariadb) with `mysqldump` or `mariadb-dump`. Rowdeo does not restore these files: the page says why, and how to do it.

## SQL files

`DELIMITER` works as in the `mysql` command, so files that create procedures and triggers run as they are. So do `#` comments and the `/*! ... */` of dumps.

## Known limits

- Users that sign in with `ed25519`, `parsec` or `sha256_password` are not supported yet. `caching_sha2_password` and `mysql_native_password` are.
- A procedure that returns several results shows the first one. The others are read and dropped, and Rowdeo says so.
- A `?` in a statement is taken for a missing value and refused, except inside quotes and comments.
- `NO_BACKSLASH_ESCAPES` and `ANSI_QUOTES` are not taken into account when a file is cut into statements.
- Doris stops a query left waiting for 15 minutes, as when a big result is paused.
