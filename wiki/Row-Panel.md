# The row panel

A row with many columns is hard to read in a grid. **Row** opens it on the side, in the [table tab](Browse-Tables#the-table-tab) and in the [results](Run-Queries). `Shift+Enter` in the grid does the same, and goes to the field of the current cell.

**Form** shows one field per column, whole. **JSON** shows the same text as [Copy As… JSON](Copy-Rows). A text longer than 20,000 characters is cut in the form until you choose **Show All**.

## Go from row to row

Use the arrows at the top of the panel, or `Alt+↑` and `Alt+↓`. The panel also follows the cell you select in the grid. `Escape` goes back to the grid, and once more closes the panel.

## Edit

On a [read-write connection](Connections#read-only-and-read-write), the fields of a table can be changed under the same [conditions as its cells](Edit-Rows#what-each-database-allows).

- `Enter`, or leaving the field, keeps the change. `Shift+Enter` adds a line break, and `Escape` drops what you typed.
- **NULL**, above the field, sets it to `NULL`. In a new row, **DEFAULT** leaves it to the server. `Shift+Tab` reaches both from the field.

Nothing is written yet: the change waits with the others until you [review and save](Edit-Rows#review-and-save).

## Shapes and points on a map

Under a geometry, a geography or a point, the form draws it on a grid of latitudes and longitudes. The field above keeps the text of the server.

- **A shape or a line** fills the grid. A bar shows a distance when the shape is small enough for it to be true everywhere.
- **A point alone** is placed in the whole world.
- **Coordinates** opens the same value as WKT, longitude first, to read or to copy.

There is no country, no street and no background: nothing is loaded from the Internet, so your data stays on your machine.

A value is only drawn in degrees when its system is known to be, like WGS 84 (SRID 4326). Otherwise, the grid shows x and y as they are, and says why.

| Database | What is drawn |
| --- | --- |
| [PostgreSQL](PostgreSQL) | `point`, `lseg`, `path`, `box` and `polygon`, which have no system, but not `circle` nor `line`. PostGIS `geometry` and `geography`. |
| [MySQL and MariaDB](MySQL) | Every spatial type. |
| [SQL Server](SQL-Server) | `geometry` and `geography`. |
| [ClickHouse](ClickHouse) | `Point`, `Ring`, `LineString`, `Polygon` and their `Multi…` types, which have no system. |
| [DuckDB](DuckDB) | `GEOMETRY`, in degrees when its type is `GEOMETRY('OGC:CRS84')`. |

Rowdeo says so, and draws nothing, for curves, for a shape that goes round a pole or covers most of the globe, and for more than 100,000 points. Heights and measures are left out. On a `geography`, long lines are drawn straight although they follow the curve of the globe.

## Several rows at once

Select several rows and the panel shows what they have in common. Columns that differ say **Different values**.

A value you enter goes in all the selected rows. It counts as one step for **Undo**, and the review lists every row. If one of the rows is marked for deletion, restore it first.

The panel takes up to 10,000 rows. The JSON of rows longer than a million characters is not shown, but **Copy As…** can still copy it.
