# Back up and restore

Copy a whole database into a new file, and bring it back later. Before anything runs, Rowdeo shows what the backup holds and what it leaves out.

- [SQLite, PocketBase and DuckDB](#sqlite-pocketbase-and-duckdb): nothing to install.
- [PostgreSQL](#postgresql): with its official tools, which you install yourself.

Other databases are not covered, even those that speak the PostgreSQL protocol: use their own tools.

Rowdeo never writes over a file or a database that exists. Backups are not encrypted: keep them as safe as the database.

## SQLite, PocketBase and DuckDB

### Back up a file

1. Right click the connection in the tree, then **Back Up…**. A read-only connection is enough.
2. Read what the backup holds, and what it leaves out.
3. Press **Back Up…** and name the new file.

The backup is a database like the first one, not an archive: you can open it with Rowdeo or any other program. It has the same access rights as the original file.

Rowdeo then opens the new file and tells what it read there. For SQLite and PocketBase, it also looks for damage in the whole copy. If the database is damaged, the copy is too: Rowdeo keeps it and says so.

### Restore a file

1. Run **Rowdeo: Restore a Backup…** from the command palette, or right click a SQLite, PocketBase or DuckDB connection.
2. Choose the backup, and read what it holds.
3. Press **Restore…** and name the new file.
4. **Add Connection** puts the restored database in your connections, read-only.

Restoring never touches a database that exists. To put the restored one in the place of another, close the programs that use it, then swap the files yourself.

### What is left out

| Database | Not in the backup |
| --- | --- |
| SQLite | Changes that are not committed, other files that your application opens with this one, functions that it adds to SQLite |
| PocketBase | Changes that are not committed, uploaded files (`pb_data/storage`), logs (`pb_data/auxiliary.db`) |
| DuckDB | Data files that views read, extensions, saved secrets, settings |

### While others use the file

- **SQLite and PocketBase** can stay in use. The backup is the database as it was when the copy started. If the database is not in WAL mode, programs that want to write wait until the copy ends, and may give up.
- **DuckDB** cannot be written to meanwhile. If another program has the file open to write, or if Rowdeo itself uses it, close it there first.

Rowdeo also refuses a name next to which another database left a file such as `shop.db-journal`, since the new database would take it for its own.

## PostgreSQL

Rowdeo runs `pg_dump` and `pg_restore`, the official tools, on macOS and Linux. Not on Windows yet. This was tested with the tools and servers of PostgreSQL 16, 17 and 18 on Linux. The tools built for macOS have not been tried yet.

They come with PostgreSQL or with its client. `pg_dump` must be at least as recent as the server. Rowdeo looks in your `PATH` and in the usual folders. If they are elsewhere, write the full path of their folder in the setting `rowdeo.postgres.toolsFolder`. Only your own settings count: a project cannot choose the program that runs.

### Back up a PostgreSQL database

Right click a database in the tree, below its connection, then **Back Up…**. A read-only connection is enough. The file is in the custom format of `pg_dump`, compressed, and only you can read it. Rowdeo reads it back to its last row before it gives it its name.

If your account may not read one of the tables, the backup stops and says which one: there is no backup with a hole in it.

Not in the backup:

- users, roles and their passwords;
- the other databases of the server, and its settings;
- the files of extensions;
- rows of foreign tables, and subscriptions to other servers.

If the database has accounts on other servers (user mappings), their passwords may be in the file. The page says so.

### Restore a PostgreSQL database

1. Right click a **read-write** PostgreSQL connection, then **Restore a Backup…**.
2. Choose the file. Rowdeo lists all that is in it, and runs nothing.
3. Press **Restore…**, name the new database, then confirm.

Rowdeo creates this database, and refuses a name that is taken. Your account needs the right to create databases. If the restore fails or you cancel it, Rowdeo removes the new database. If it cannot, it says so and names it.

> **Only restore a file you trust.** It holds SQL that runs with all the rights of your account, on the other databases of the server too. If the account is a superuser, the file can run programs on the server. Rowdeo tells you which case is yours, and asks first.

Not restored: owners and rights (everything belongs to your account), settings of the database, its encoding and sort order, tablespaces, and subscriptions.

Rowdeo reads the archives of `pg_dump`, like its own backups. It refuses a `.sql` script, which could run commands on your own computer. A file made by a newer `pg_dump` needs a `pg_restore` as recent.

### Password and encryption

The password goes straight to the tool. It is never in its arguments, its environment, a file or a message. A password with a line break cannot be used. The tool ignores your own PostgreSQL settings, such as `PGPASSWORD`, `.pgpass` or a service file.

With an encrypted connection, the tool checks the certificate and the name of the server, and never falls back to an unencrypted one. There is one limit: the tool gets a list of the authorities that your system trusts, and cannot ask the system about each certificate as Rowdeo does. It will not notice a certificate that was revoked.

## What stays after a failure

Nothing. A new file only takes its name once it is complete, and a new database is removed. If the computer or Rowdeo itself crashes, two things can stay, and you can delete them:

- a folder whose name starts with `.rowdeo-`, next to the new file;
- the new PostgreSQL database, which is not complete.
