# Back up and restore

Copy a whole SQLite, PocketBase or DuckDB database into a new file, and bring it back later. Nothing to install.

Other databases are not covered: use their own tools, such as `pg_dump` or `mysqldump`.

## Back up

1. Right click the connection in the tree, then **Back Up…**. A read-only connection is enough.
2. Read what the backup holds, and what it leaves out.
3. Press **Back Up…** and name the new file.

The backup is a database like the first one, not an archive: you can open it with Rowdeo or any other program. It has the same access rights as the original file, and is not encrypted.

Rowdeo then opens the new file and tells what it read there. For SQLite and PocketBase, it also looks for damage in the whole copy. If the database is damaged, the copy is too: Rowdeo keeps it and says so.

## Restore

1. Run **Rowdeo: Restore a Backup…** from the command palette, or right click a SQLite, PocketBase or DuckDB connection.
2. Choose the backup, and read what it holds.
3. Press **Restore…** and name the new file.
4. **Add Connection** puts the restored database in your connections, read-only.

Restoring never touches a database that exists. To put the restored one in the place of another, close the programs that use it, then swap the files yourself.

## What stays after a failure

Nothing. The new file only takes its name once it is complete. If the copy fails, or if you cancel it or close its tab, what was written is removed. Only a crash of the computer or of Rowdeo can leave a folder whose name starts with `.rowdeo-` next to the new file: you can delete it.

Rowdeo never writes over a file, even if you agree to replace it in the window that asks for the name. It also refuses a name next to which another database left a file such as `shop.db-journal`, since the new database would take it for its own.

## What is left out

| Database | Not in the backup |
| --- | --- |
| SQLite | Changes that are not committed, other files that your application opens with this one, functions that it adds to SQLite |
| PocketBase | Changes that are not committed, uploaded files (`pb_data/storage`), logs (`pb_data/auxiliary.db`) |
| DuckDB | Data files that views read, extensions, saved secrets, settings |

## While others use the database

- **SQLite and PocketBase** can stay in use. The backup is the database as it was when the copy started. If the database is not in WAL mode, programs that want to write wait until the copy ends, and may give up.
- **DuckDB** cannot be written to meanwhile. If another program has the file open to write, or if Rowdeo itself uses it, close it there first.
