# Migrations

**Show Migrations** reads what Flyway, Prisma or Rails did in a database, and compares it with the files of your project: which migrations are applied, which are pending, and which failed.

It is in the menu of the place that holds the tables: a schema, a database, or the connection itself for SQLite and libSQL. It works on a [read-only](Connections#read-only-and-read-write) connection.

It only reads. Rowdeo never runs, repairs or marks a migration: use the tool itself.

## The files of the project

Rowdeo looks for the migrations in the folders open in VS Code, by the usual names of each tool, and says which folder it used. With several, or none, choose it with **Choose Folder…**. Rowdeo remembers it for this table, in this workspace.

Without a folder, you still see what the database knows, but not what is pending.

Click a migration to open its file. After a change, **Read Again**.

## The lists

- **Failed.** The tool wrote that it failed, or that it started without an end. What it did before the error may still be there. With Prisma, the error is shown.
- **Pending.** A file that never ran, or a repeatable migration of Flyway whose file changed since.
- **Not the same as the files.** It ran, but its file changed after, or is not there: deleted, or on another branch.
- **Left out.** Flyway will not run it, or it was rolled back, undone or deleted from the history.
- **Applied.** The last one comes first.

## What each tool says

| | Its table | Files Rowdeo reads | A failure |
| --- | --- | --- | --- |
| Flyway | `flyway_schema_history` | `V…__….sql`, `R__….sql` and `B…__….sql`, in the folder and those inside | Written only when the database cannot undo the migration, as in MySQL. Elsewhere it is still pending. |
| Prisma | `_prisma_migrations` | `<name>/migration.sql` | Written, with the error |
| Rails | `schema_migrations` | `<version>_<name>.rb`, in the folder and those inside | Never written: it is still pending |

Rails does not say when a migration ran, or whether its file changed since. Changes made with `prisma db push` are not migrations, so they are not here.

## Where it works

PostgreSQL, MySQL, MariaDB, SQL Server, ClickHouse, SQLite, libSQL and DuckDB, as far as the tool itself supports them. The other databases do not have it yet. On MongoDB, Prisma has no migrations, and Rowdeo does not read those of Flyway.

## Limits

- Rowdeo does not read the settings of the tools. A table with another name is found if it still speaks of `migration`, `flyway`, `schema_history` or `schema_version`. Other prefixes, separators or endings of files are not known, and `outOfOrder` or `target` are not taken into account.
- Migrations of Flyway in Java are listed once they ran, without their file. Before, Rowdeo does not see them.
- A repeatable migration with placeholders, such as `${user}`, may have changed: Rowdeo cannot tell.
- Rowdeo does not compare the tables themselves with the migrations.
