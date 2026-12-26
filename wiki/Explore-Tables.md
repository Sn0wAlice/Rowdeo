# Explore a table

**Explore** shows a table or a view as a dashboard instead of rows. Open it with the chart button next to a table in the tree, or switch between **Rows** and **Explore** at the top of a [table tab](Browse-Tables#the-table-tab).

## What you see

- **Totals:** the rows, the period covered by the first column of dates, how much of the table is filled (not `NULL`), and the number of columns.
- **What stands out:** up to three things found on their own. A period with at least twice the usual number of rows, a value that takes much more than its share, and two columns of numbers that move together. Nothing is shown when nothing is clear.
- **A card per column:** bars for numbers and dates, the most frequent values for texts, booleans and enums. Below, how much is filled and how many different values there are.

Click the name of a column to see its chart in full, with its lowest, mean and highest values.

## Filter by clicking

Click a value, or a bar in the full chart, to keep only its rows. The condition goes in the `WHERE` field, where you can read and change it. Another click adds to it. **Rows** then shows the rows behind the numbers, and **Clear Filter** goes back to the whole table.

## What the numbers cover

The first line always says it:

| It says | It means |
| --- | --- |
| All … rows | Every row was read. |
| Sample | The table is big: only some rows were read, taken at random. Rare values can be missing. |
| Only the first … rows | The server could not pick rows at random. The others may look quite different. |

**Read All Rows** counts everything. It can take a while and load the server; **Cancel** stops it there too. Percentages are always those of the rows that were read.

Where the limits are depends on the database: see [PostgreSQL](PostgreSQL#exploring) and [ClickHouse](ClickHouse#exploring).

## Good to know

- Each column is a query of its own. Rows written meanwhile can make two cards differ slightly.
- Documents, arrays and binary data are only checked for `NULL`.
- Columns named like identifiers (`id`, `customer_id`) are left out when looking for columns that move together, and only the first eight columns of numbers are compared.
- Two columns that move together do not prove that one causes the other.
