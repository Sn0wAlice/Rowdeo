# Import rows

Rowdeo reads the rows of a file or of another table, even on another server, and writes them into a table that exists or a new one. You see the SQL before anything is written.

The connection that receives the rows must be [read-write](Connections). On a read-only one, the menu entries are not there.

## Where to start

| To write into | Do this |
| --- | --- |
| A table that exists | Right click it in the tree, then **Import…** |
| A new table | Right click the schema, or the database for MySQL, ClickHouse, MongoDB and Cloudflare D1, or the connection for SQLite, then **Import into a New Table…** |

Then say where the rows are:

- **File…**: CSV, TSV, Excel, OpenDocument, Parquet, Avro or Arrow. A CSV file may be compressed (`.csv.gz`).
- **Another Table…**: a table or a view of any connection, read-only ones included. To copy the result of a query, [export it](Export-Rows) first.

On MongoDB, rows become documents: [types, `NULL` and `_id`](MongoDB#importing) have their own rules.

## The page

- **Sheet** is there when a workbook has several.
- **The first line holds the names** is there for CSV files. Rowdeo guesses it: correct it when the guess is wrong.
- **Empty texts are NULL** writes `NULL` for them everywhere. Without it, an empty text stays one where a text can go, and becomes `NULL` in a column of numbers, dates or booleans.
- **Columns** says what goes where. In a table that exists, each column gets the one with the same name, whatever the case, and you can choose another or its default value. In a new table, untick a column to leave it out of every row, and change its name or its type: a type is SQL, so `varchar(20) NOT NULL` works.

**Review SQL** shows the statement that makes the table, and the one that writes the first rows. The others are written the same way, with bound values. **Import** starts it. You can close the page meanwhile: a notification follows the import, and can cancel it.

## If something goes wrong

A row that the table refuses stops the import, and the message says which one. What stays in the table depends on the database:

| Database | After an error or **Cancel** |
| --- | --- |
| PostgreSQL and its cousins, SQLite, PocketBase, libSQL, DuckDB | Nothing is written. |
| [Cloudflare D1](Cloudflare-D1#editing) | A new table is removed, unless the connection is lost while D1 makes it: an empty one may stay. In an existing table, the rows already written stay. |
| MySQL, MariaDB, TiDB, SingleStore | Nothing is written. In a table whose engine has no transactions, such as MyISAM, the rows before the error stay. |
| ClickHouse | It has no transactions: in a table that exists, the rows before the error stay. |
| MongoDB, Percona Server for MongoDB | In a collection that exists, the documents before the error stay, and Rowdeo counts them. |

A new table is always all or nothing: Rowdeo removes it if the import does not end. The review says which case you are in.

If your computer stops in the middle, or the connection is lost, a new table of MySQL, ClickHouse, CockroachDB or YugabyteDB may stay with a part of the rows.

## Types and values

Types are guessed from the file, or taken from the other table. Look at them before you import: they come from the first rows.

- **Codes stay whole.** A CSV column with `007` is text, not the number 7.
- **Numbers keep their digits.** A CSV column with numbers of more than 15 digits is a decimal, not a float.
- **Dates** are read in the form that the whole column fits. When `01/02/2024` could be read both ways, look at the preview.
- **Booleans, bytes and times** are written as the database writes them: `true` becomes `1` in MySQL, and a time with a time zone is the same instant on the other side.

SQLite, MySQL, ClickHouse and DuckDB would store some values changed: `300` becomes `44` in a `UInt8` of ClickHouse. Rowdeo refuses them instead and names the column. Give it a wider type, or make it text. PostgreSQL refuses most of them itself, but rounds decimals and fractions of a second that a column has no room for.

From MongoDB, `(other fields)` holds, as JSON, what does not fit in the other columns, and [fields that the page never showed](MongoDB#importing). A column that you left out is never in it.

Keys, indexes and constraints are not copied from another table.

## Limits

- CSV files must be in UTF-8. Save the others in UTF-8 first.
- The first row of an Excel sheet holds the names. A `.gz` file must be a CSV one.
- An Excel, Avro or Arrow file is read whole in memory. For a very big one, prefer CSV or Parquet.
- A table cannot be imported into itself. On MongoDB, neither can a view of the same database go into a collection that exists: it could read what is being written, and never end.
- libSQL ends a transaction that waits for more than a few seconds. If the source is that slow, the import fails and nothing is written.
- PocketBase only knows the tables that it made: rows can go into those, but not into a new one, nor into its own tables, which start with `_`.
- SQL Server, Apache Doris, StarRocks, RisingWave, QuestDB and H2 cannot receive an import. Their tables can be copied elsewhere.
- With VS Code connected to another machine, the file is read on that machine.
