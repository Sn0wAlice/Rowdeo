# Charts

**Chart** draws the rows of a grid, in the [table tab](Browse-Tables#the-table-tab) and in the [results](Run-Queries). It draws the selected cells if you selected more than one row, and every loaded row otherwise.

To keep a chart with its query and some text around it, write a [document](Documents).

![A query, and its result as a bar chart](images/chart.webp)

## Which rows are drawn

A grid loads its rows in batches, so a chart may show only a part of them. The line above the drawing always says which: *All 120 rows*, *The 12 selected rows*, or *Only the 1,000 loaded rows: there may be more*. For the whole table, load the rest first, or [explore it](Explore-Tables): there, the database does the counting.

- The rows are those of the moment you opened the chart. Close it and open it again to draw the ones loaded since.
- In a table tab, changes you have not saved yet are drawn too, and the line says so. Rows marked for deletion are left out.
- A chart reads up to 100,000 rows.

## Choose what to draw

Rowdeo starts with the chart that fits the columns: lines when there is a date, bars when there are groups to compare, points for two numbers. Change anything:

- **Bars**, **Lines**, **Areas**, **Pie** or **Points**.
- The column that goes across, or that rows are grouped by. **Row number** follows the order of the grid.
- The values: up to four columns at once, or one for a pie and for points. **Number of rows** counts them.
- The order of bars and slices: the largest first, or as in the rows.

When several rows have the same value across, their numbers are added up, and the name says **Sum of**. Points are never added up.

A chart shows 200 bars at most, and says so when there are more. A pie keeps seven slices and puts the rest in **Other**. It cannot show negative numbers.

## Read the values

Point at the chart, or go to it with `Tab` and use the arrow keys. `Page Up` and `Page Down` go faster, `Home` and `End` go to the first and last value.

The drawing is rounded to the pixel, but the values you read are not: they have every digit the database sent, and sums of decimals and big integers are exact. A line stops where there is no number. Rows with nothing to draw are counted above the chart.

Times are drawn as they are written. If they have different time zones, the axis uses the one of the first row.
