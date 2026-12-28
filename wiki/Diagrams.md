# See tables as a diagram

A drawing of the tables of a schema, with their columns and the links between them. It only reads the catalog, so it works on read-only connections too.

Right click the place that holds the tables, then **Show Diagram**: a schema, a database, or the connection itself for SQLite and libSQL.

## Read it

- A **solid line** is a foreign key, declared in the database. The arrow points to the table it refers to.
- A **dashed line** is a guess: nothing declares it, but the names suggest it, as `customer_id` does for `customers`. A guess can be wrong. **Guessed links** hides them all.
- A **bold** column is in the primary key.
- A table of another schema, with a grey name, is there when a key leads to it. Only the columns of that key are shown.

A key of several columns is one line, from its first column. Select a table to read all of its links in words, on the left.

Views are left out. So are partitions: their parent stands for them.

## Find your way

- **Find a table or a column** filters the list. Enter goes to the first table, then the arrow keys go through the others.
- **Only Its Links** keeps the selected table and those linked to it, and arranges them again. It is the best way to read a big schema.
- **Columns** shows them all, only those of the keys and the links, or none. Rowdeo starts with less when there are more than 40 tables, and with none above 400.
- Drag or scroll to move. Pinch, or scroll with Ctrl or Cmd, to zoom. With the keyboard, the arrow keys move the diagram, `+` and `-` zoom, `0` shows everything.

A table with more than 40 columns shows its keys, its links and its first columns. The list on the left has all of them.

Rowdeo arranges the tables, and you cannot move them by hand. In a big schema, a line may pass behind a table that has nothing to do with it.

The diagram is a picture of the moment you opened it. **Refresh** reads the tables again.

## Export

**Export…** writes what you see, with the same tables, columns and links, always on white. A legend says which links are guesses.

| | |
| --- | --- |
| PDF | One page of lines and text: sharp at any size, and you can search it. Names in alphabets that PDF readers have no font for are small pictures. |
| PNG | An image. A very big diagram is reduced to fit, and Rowdeo says so: prefer the PDF. |
| Web page | One file with no script and nothing remote. |

The files are made on your computer, and nothing is sent anywhere. They hold the names of your tables and columns, never the rows.

## What each database gives

| | Links |
| --- | --- |
| PostgreSQL, SQL Server, MySQL, MariaDB, SQLite, libSQL, Cloudflare D1, DuckDB | Declared, then guessed |
| ClickHouse | Guessed only: it has no foreign keys. Its primary key sorts the rows, and two rows can have the same. |
| MongoDB | Guessed only. Nothing declares the fields either: Rowdeo reads the first 20 documents of each collection, and shows the fields it finds, with their types. |

The databases that speak the protocol of PostgreSQL or MySQL, such as CockroachDB or TiDB, have no diagram yet. Neither do PocketBase and data files, such as CSV and Excel.

To go from one row to the ones it is linked to, see [Follow relations](Follow-Relations).
