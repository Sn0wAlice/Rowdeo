# Compare two structures

What does production lack that your test database already has? **Compare Structure With…** reads the tables of two schemas, shows what differs, and writes the SQL that brings one to the other.

It is in the menu of the place that holds the tables: a schema, a database, or the connection itself for SQLite and libSQL. Then choose the other side, on the same connection or on another one. Both must be the same kind of database: PostgreSQL with PostgreSQL, not with MySQL.

Comparing only reads the catalog of both servers, never your rows, and works on a [read-only](Connections#read-only-and-read-write) connection. To compare the rows, see [Compare tables](Compare-Tables).

## Which side changes

The place you started from is **the model**. The other one is **the one to change**: the SQL is for it. **Swap Sides** turns them around.

## What you see

- **Tables that differ.** Each difference is a line, with the text of both sides. Tick those to bring over. What the model adds or changes is ticked. What only the other side has is not: ticking it removes it.
- **Missing tables.** The SQL makes them, with their keys, checks and indexes.
- **Tables that Rowdeo cannot make, or could not compare**, each with the reason.
- **Tables only in the one to change.** They are named, and that is all: Rowdeo never writes the removal of a whole table.

## What counts as the same

- A key, a check or an index whose name alone differs is the same. Servers often choose these names themselves.
- The order of the columns does not count.
- Names that point to the compared schema itself, such as a type of PostgreSQL, follow it to the other side. Types are not compared: one that a column needs must be there already.
- A column that was renamed is one to add and one to remove. If you tick both, its values are lost: rename it in the [form of the table](Edit-Structure) instead.

## Change it

Open a table to read its SQL, with what it would lose. Nothing runs from this page.

- **Review in the Table Editor…**, on a read-write connection, opens the [form of the table](Edit-Structure) with the changes in it and shows the statements again. They only run once you confirm. If the table changed since the comparison, the form says so and drops them. After a change, the page compares again by itself.
- **Open as a Script** writes the SQL of everything ticked in an editor, for one connection. New tables come first, each one after those that it refers to. Read it, then run it yourself, on a copy first if you can.

Two new tables that refer to each other cannot both come first. The script leaves one key out and says so in a comment: run it, then compare again to add the key.

## What Rowdeo shows without writing it

Some differences have no box to tick, and say why:

- computed columns, and expressions that the form of the table cannot write;
- what follows the columns, such as the engine, the partitions or the storage settings;
- what the database cannot change in a table that exists.

A new table leaves out the options that follow its columns, and the script lists them. When a column itself cannot be written, Rowdeo does not make the table: start from its definition, in the [menu of the table](Table-Actions).

## What is not compared

Views, triggers, functions, procedures, sequences on their own, rights and the rows. On most databases, comments too: MySQL and MariaDB compare those of the columns. The start and the step of automatic numbers do not show either.

So “alike” means that the columns, keys, checks and indexes are the same, not that everything is.

## Which databases

PostgreSQL, MySQL, MariaDB, SQL Server, ClickHouse, SQLite, libSQL, DuckDB, MongoDB and Percona. MongoDB has no declared columns: its indexes and validation rules are compared.

The other databases do not have this yet.
