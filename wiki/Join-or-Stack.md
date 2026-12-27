# Join or stack

Put the rows of several tables, queries or files together without writing SQL, even when they come from different databases. A PostgreSQL table and a CSV file, for example.

- **Join** puts two sources side by side: each row of the first gets the rows of the second that match it.
- **Stack** puts two or more sources one after the other.

## Start

| To begin with | Do this |
| --- | --- |
| A table or a view | Right click it in the tree, then **Join or Stack…** |
| The query of a `.sql` file | Open the menu next to the run button, then **Join or Stack Query…** |
| Anything, files included | Run **Rowdeo: Join or Stack…** from the command palette |

Then choose the other source: a table of any connection, a CSV, Excel, Parquet, Avro or Arrow file, or a `.sql` file that is open and has a connection.

A query runs again each time, on a connection where the server refuses writes. Some databases [cannot enforce that](Security): Rowdeo then shows you the query and asks before it runs.

For a CSV file, untick **The first line holds the names** when it has no header.

## Join

**Rows match when these are the same** holds the columns to look at. Rowdeo guesses them from the names: check them. **Add Columns** asks for one more pair, and rows then match only when all of them do.

**Keep** says what happens to rows that match nothing: left out, or kept from one side or both, with `NULL` on the other side.

A row that matches several rows comes several times. `NULL` matches nothing, not even another `NULL`.

Tick the **Columns to show**. When both sources have a column of the same name, the name of the source follows it.

## Stack

Columns with the same name go together. Choose another one for a source, or `NULL` to leave it empty. **Add Source…** adds as many as you need.

- **Leave out rows that come again** keeps the first of the rows that are the same.
- **Add a column that says which source a row comes from** does what it says.

## What counts as the same

The same as when you [compare tables](Compare-Tables#what-counts-as-the-same): numbers by their value, times as instants, and everything else as the grid shows it. An `integer` can match a number that a CSV file holds as text.

## The result

It opens in the Rowdeo Results panel, like any query: draw a [chart](Charts) or a [pivot table](Pivot-Tables), [copy](Copy-Rows) or [export](Export-Rows) it. To keep it in a database, export it, then [import](Import-Rows) the file.

Rowdeo does this work on your computer, so the types are those of DuckDB. Where the sources disagree, the column becomes text.

## Limits

- All the rows of each source are read, over the network when there is one. A smaller query as a source goes faster than a whole big table. **Cancel** stops the servers too.
- The sources are read one next to the other, not at the same instant.
- Big sources go to disk, not to memory: up to 10 GB of temporary files in a private folder of your computer. They are not encrypted, and are removed once the result is read whole, replaced or cancelled.
