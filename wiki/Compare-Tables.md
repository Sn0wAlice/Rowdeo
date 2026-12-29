# Compare tables

Rowdeo finds what differs between two tables or two queries, even on two different databases, then writes the SQL that makes one like the other. You review it before anything is written.

## Start

| To compare | Do this |
| --- | --- |
| A table or a view | Right click it in the tree, then **Compare With…** |
| The query of a `.sql` file | Open the menu next to the run button, then **Compare Query With…** |
| The results on screen | Click **More**, then **Compare…**, above the grid |

Then choose the other side: a table of any connection, or a `.sql` file that is open and has a connection.

A query runs again for each comparison, on a connection where the server refuses writes. Some databases [cannot enforce that](Security): Rowdeo then shows you the query and asks before it runs. If the query has parameters, Rowdeo asks for their values once, when the page opens.

## The columns

Columns with the same name go together. Choose another one, or **Not compared** to leave a column out.

**Key** marks the columns that say which rows are the same. Rowdeo takes the primary key when both sides have its columns. Without a key, whole rows are compared: a row that changed counts once on each side.

Two rows with the same key on one side stop the comparison, and the message says which. Add a column to the key.

## What counts as the same

- **Numbers** by their value: `1.50` is `1.5`.
- **Booleans** by their meaning: `true` is `1`.
- **Times** as instants. One without a time zone is read as UTC.
- **Everything else** as the grid shows it, JSON included: case, accents and spaces count.
- `NULL` is only like `NULL`, not like an empty text.

## The differences

**Changed** shows both values in the cells that differ, the left above the right. Long values are cut, and start near the first difference. **Only on the left** and **Only on the right** show the rows that the other side does not have.

## Make one side like the other

Choose the side to change, and what to do: add the missing rows, update the ones that changed, delete the extra ones. **Delete is off until you tick it.**

**Review SQL** shows every change. Then:

- On a [read-write](Connections) connection, **Write Changes** runs them with bound values. A row that changed since the comparison is not overwritten.
- On a read-only one, **Open as SQL File** gives you the script to run elsewhere.

Compare again afterwards: what was found is out of date.

What each database allows is what it allows when you [edit rows](Edit-Rows#what-each-database-allows):

- A table with no primary key can only receive new rows.
- ClickHouse can only receive new rows, and has no transactions: after an error, the rows before it stay. The review says so.
- Columns that the server computes are compared, but not written.

## Limits

- Up to 5,000 changes are written at a time. Compare again for the next ones.
- The two sides are read one next to the other, not at the same instant. If rows change meanwhile, they may show as differences.
- Big tables are compared on disk, not in memory: up to 10 GB of temporary files in a private folder of your computer. They are not encrypted, and are removed when you close the page.
- Bytes can be compared, but not written into ClickHouse.
