# SQLite, PocketBase and libSQL

| | SQLite, PocketBase | libSQL |
| --- | --- | --- |
| Where | a file on this machine | a server: port 8080, or 443 with TLS |
| Edit rows | add, change and delete | add, change and delete |
| Read-only | enforced by SQLite | not possible: always read-write |

SQLite is built into Rowdeo, so there is nothing to install.

## Opening a file

Choose the file with **Browse…**, or type its full path. Rowdeo never creates a file: a wrong path is an error, not a new empty database.

Rowdeo keeps no file open between two actions. While a query runs, or while a big result is paused, other programs may have to wait before they can write: finish or cancel it when you no longer need the rows.

Do not open a file that a container or another machine is using. Locks do not cross that border, and the file could be damaged. Open a copy.

## Read-only

The file is opened read-only, and SQLite itself refuses to write to it. That also covers files you add with `ATTACH`. `VACUUM INTO`, the one statement that could still write a new file, is refused too.

A database in WAL mode needs two small files next to it, ending in `-wal` and `-shm`, even to be read. SQLite may create them. If the folder does not allow it, Rowdeo says so: copy the database and those files to a folder of yours.

## Exploring

[Explore](Explore-Tables) reads the whole table up to 1 million rows, or 100,000 when the file is over 512 MB. Beyond, and for views, it reads the first 100,000 rows. Dates written as text, such as `2024-02-29 12:00:00`, are shown as dates.

## Editing

All the changes are saved in one transaction, or none. Each row is checked first: if it is not as you loaded it, nothing is written.

A table without a primary key shows `rowid`, SQLite's own number for each row, as a first column. It is what tells the rows apart, so they can be edited too. Views and virtual tables cannot.

In SQLite each value has its own type, whatever the column says. Rowdeo shows the type in the SQL you review: `5` is a number, `'5'` a text and `X'05'` bytes. If a column would turn your value into another, such as `007` into `7`, it is refused rather than changed silently.

## Backups

[Back up](Backups) a file while other programs use it, and restore it into a new one. This is not possible for libSQL.

## PocketBase

Open `pb_data/data.db`. If PocketBase runs in a container or on another machine, open a copy.

The tables whose name starts with `_` hold its collections, settings and accounts. PocketBase keeps them in memory while it runs, so Rowdeo shows them without letting you edit them in the table tab. Your own SQL can still change them on a read-write connection: better not.

## libSQL

Type the host without `libsql://`. An access token goes in **Password**, and **User** stays empty.

Whether a token can write is decided when it is made, and the server does not tell. Rowdeo cannot promise read-only, so these connections are always shown as read-write. To be safe, use a read-only token.

## Known limits

- libSQL has been tested on its own server, not yet with a Turso account.
- A big result comes slowly from libSQL: about 50 seconds for a million rows.
- A name between brackets that contains `;` or a quote, such as `[a;b]`, cuts the statement there. Write `"a;b"` instead.
- Encrypted files cannot be opened, and extensions cannot be loaded.
- Math functions such as `sqrt` or `log` are missing on files.
- Text that is not valid UTF-8 is shown with `�` and cannot be written back.
