# Pivot tables

**Pivot** groups the rows of a grid and crosses them, in the [table tab](Browse-Tables#the-table-tab) and in the [results](Run-Queries). It reads the selected cells if you selected more than one row, and every loaded row otherwise.

![Sales by country and by category in a pivot table](images/pivot.webp)

## Which rows are counted

The table is computed in VS Code, from the rows of the grid. It asks the server for nothing, so it works on any result, on every database, and on just the cells you select. The line above it always says which rows were read, for example *Only the 1,000 loaded rows: there may be more*.

For the whole of a large table, load more rows first, or let the database do it with `GROUP BY` in a [query](Run-Queries).

- The rows are those of the moment you opened it, up to 100,000.
- In a table tab, changes you have not saved yet count, and the line says so. Rows marked for deletion do not.

## Build the table

Rowdeo starts with a table that fits the columns. Change it by dragging the columns at the top:

- to **Rows** or **Columns**, to group by them. Dates can be grouped by day, month or year;
- to **Values**, to fill the cells. **Number of rows** goes there too.

Drag a column out of its place, or use its cross, to remove it.

Everything works without a mouse:

| Key | Action |
| --- | --- |
| `Tab`, `Shift+Tab` | Go from column to column |
| `Enter` on a column at the top | Add it: numbers to **Values**, the others to **Rows** or **Columns** |
| `←`, `→` on a placed column | Move it before or after the next one |
| `↑`, `↓` on a placed column | Move it between **Rows**, **Columns** and **Values** |
| `Delete` on a placed column | Remove it |

**Order** sorts the lines by name, or puts the largest first, by the total of the first value.

## What the cells show

| Choice | Meaning |
| --- | --- |
| **Sum** | Exact, for decimals and big integers too |
| **Average** | The exact sum divided, rounded to six decimals more than the values have |
| **Smallest**, **Largest** | For numbers and dates |
| **Count** | Rows where the column is not `NULL` |
| **Different values** | Without `NULL`. `1.0` and `1.00` are one value |

`NULL` is ignored, as in SQL. Values that are not finite numbers, such as `NaN`, are left out of sums, averages, smallest and largest, and counted above the table. An empty cell means that there is nothing to show.

**Total** is computed from the rows, not from the cells: the average of a line is the one of its rows. The page shows 500 lines and 60 columns of cells at most, and says so. Totals still count everything.

Days, months and years are those written in the grid: times in different time zones are not converted.

## Draw it

**Chart**, at the top, draws the table as a [chart](Charts), without its totals. It starts with the first value and up to four columns. `Escape` goes back to the table.
