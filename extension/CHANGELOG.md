# Changelog

## 1.0.1

### New

- **Type in a selected cell** of a table to replace its value.
- **Paste several cells** from a spreadsheet or another grid. From a new row, the missing rows are added.
- **`Delete`** sets the selected cells to `NULL`.

### Fixed

- **Paste, copy and cut** work in a cell being edited and in the row panel.
- **Paste into the selected cell** of a table, without opening it first.
- The right click in a cell being edited has **Cut**, **Copy** and **Paste**.
- **Add Row** and **Duplicate Row** leave the keyboard in the grid, on the new row.

## 1.0.0

The first stable version.

### New since 0.1.0

- **MongoDB** and Percona Server for MongoDB: browse, query, edit, explore, import and export.
- **Cloudflare D1**, with all the databases of an account.
- **A database for each query file**, chosen in the tree or in the status bar. No more `USE` at the top.
- **Go to a table** or a routine by its name, filter the tree, and choose its layout.
- **Query builder**, history, and a library of saved queries and tables.
- **Execution plans**, estimated or measured, and two of them side by side.
- **SQL formatting**, and go to the definition of a table or an alias.
- **Diagrams** of a schema, to export as a PDF, an image or a web page.
- **Structure**: make or change a table in a form, compare two schemas, check the indexes, rename, empty or drop a table, and generate scripts.
- **Procedures and functions** to read, run and edit, and the migrations of Flyway, Prisma and Rails.
- **Activity of a server**: sessions, who blocks whom, figures, replication and the heaviest statements.
- **Users and roles**: who can do what, and how to change it.
- **Back up** SQLite, DuckDB, PostgreSQL, MySQL and MariaDB, and restore the first three.
- **Documents**: a block can use the values of another one.

### Fixed

- **Refresh** and **Search Database…**, at the top of the connections, no longer depend on what is selected in the tree.
- A ClickHouse connection whose read-only has a gap now says so.

## 0.1.0

The first preview, for the PostgreSQL and MySQL families, SQL Server, ClickHouse, SQLite, DuckDB and data files.
