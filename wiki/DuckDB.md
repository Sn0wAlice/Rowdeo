# DuckDB and data files

| | DuckDB | CSV, Parquet | Excel, Avro, Arrow |
| --- | --- | --- | --- |
| Where | a database file on this machine | a data file on this machine | a data file on this machine |
| Edit rows | add, change and delete | no | no |
| Read-only | enforced by DuckDB | not possible: always read-write | enforced by DuckDB |

DuckDB 2.0 is built into Rowdeo, so there is nothing to install. It reads files made by DuckDB 1.0 and later.

## Opening a database

Choose the file with **Browse…**, or type its full path. Rowdeo never creates a file: a wrong path is an error, not a new empty database.

DuckDB lets either one program write to a file, or several read it. Rowdeo keeps no file open between two actions, and waits 3 seconds when another program has it. It does keep the file while a query runs, while a big result is paused, and after a statement whose effects last, such as `BEGIN`, `SET` or `CREATE`: close that result to free the file.

For the same reason, a read-only connection and a read-write one to the same file take turns.

## Opening a data file

- **CSV** also opens TSV files, and files compressed with gzip. DuckDB finds the separator, the header and the types by itself. It reads the whole file for that up to 16 MB, and the first 20,480 rows beyond.
- **Parquet** has its types in the file.
- **Excel** opens `.xlsx`, `.xlsm`, `.xlsb`, `.xls` and `.ods` workbooks, with one view for each sheet that is not empty. [How a sheet becomes a table](#excel-sheets) is below.
- **Avro** opens container files, whatever their compression.
- **Arrow** opens the file format, which is also Feather version 2, and the stream format.

But for Excel, the file shows as one view, named after it: `sales.csv` is `sales`. On a read-write connection, a query can join it with other files, such as `FROM sales JOIN read_parquet('/data/customers.parquet') USING (id)`.

What you create on such a connection is in memory, and gone when its result closes.

## Excel sheets

- The first row gives the names of the columns when it has only text. Otherwise they are the letters of Excel: `A`, `B`, `C`. A column without a title takes its letter too.
- A column gets a type when all its cells agree: whole numbers, numbers, dates, times, durations, true or false. If not, it is text, and errors such as `#N/A` show as they are.
- Excel rounds numbers longer than 15 digits, so long identifiers are often kept as text there. A column of such texts is read as whole numbers when nothing is lost: `007` stays text.
- Formulas show the result that was saved with the file. Formatting is ignored: `12%` is `0.12`.
- The whole workbook is loaded in memory. Avro and Arrow files are read piece by piece.

## Read-only

A DuckDB database is opened read-only, and DuckDB refuses to write to it. That would not be enough: `COPY` or `ATTACH` could still write another file. So Rowdeo also cuts the connection off from every other file, the network and extensions, and locks these settings. `read_csv('other.csv')` is therefore refused too: use a read-write connection for that.

Sorting more than your memory can hold fails on a read-only connection, since DuckDB cannot write temporary files.

Excel, Avro and Arrow files are read by Rowdeo, which hands their rows to DuckDB. DuckDB never has the file itself, and is locked in the same way.

For CSV and Parquet, DuckDB has no setting that allows reading but not writing: `COPY … TO` could replace it. These connections are always shown as read-write. Rowdeo itself never writes to the file, only your own SQL can.

## Exploring

[Explore](Explore-Tables) reads the whole table up to 10 million rows, or 256 MB for a data file. Beyond, it reads a sample of about 100,000 rows spread over the table. For views and bigger data files, it reads the first 100,000 rows.

## Editing

All the changes are saved in one transaction, or none. Each row is checked first: if it is not as you loaded it, nothing is written.

A table without a primary key shows `rowid`, DuckDB's own number for each row, as a first column. It is what tells the rows apart, so they can be edited too. Views cannot.

DuckDB rounds a number that has too many digits for its column. Rowdeo refuses it instead: `1.005` does not go into a `DECIMAL(10, 2)`.

Lists, structs and maps are edited as text, the way they are shown: `[1, 2]`, `{'a': 1}`, `{key=1}`. A `UNION` is shown without the name of its member, so it cannot always be written back.

## Backups

[Back up](Backups) a DuckDB database into a new file, and restore it. Data files need no backup of this kind: copy them.

## Known limits

- Extensions are never downloaded on their own. On a read-write connection, you can `INSTALL` and `LOAD` one yourself.
- Encrypted databases cannot be opened, nor workbooks with a password.
- Some types of Avro and Arrow have no equal in DuckDB and show as text: a value that can be of several types, or a decimal of more than 38 digits. Inside a list or a structure, durations and times in nanoseconds do too.
- An Arrow duration finer than a microsecond is an error, since DuckDB would cut it.
- Lines of a CSV file that do not look like the others may be skipped when they come before the header that DuckDB finds.
- A statement with parameters, such as `$1`, is refused: write the values.
