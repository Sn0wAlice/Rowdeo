# Build a query

The query builder writes a `SELECT` for you: pick tables, join them, tick columns. The SQL stays in sight and follows each choice, so it is also a way to learn it.

![Three joined tables in the query builder, with the SQL on the right](images/builder.webp)

## Start

- Right-click a table, a view or a connection in the tree, then **Build Query…**
- Or run **Rowdeo: Build Query…** from the command palette.

It is offered for PostgreSQL, MySQL, MariaDB, ClickHouse, SQLite, PocketBase, libSQL, Cloudflare D1, DuckDB and data files.

## Tables and joins

**Add Table…** lists the tables that have a link with those of the query, already joined for you. **Another Table…** goes through the whole connection.

Rowdeo joins with the keys that the database declares. When there are none, it may guess from the names: the line is dashed and a warning asks you to check it. A guess can be wrong.

To join two tables yourself, either:

- drag a column onto a column of the other table,
- or choose both columns under **Joins**, which works with the keyboard alone.

**Add Columns** joins on several columns at once. **Also rows that match nothing** keeps the rows of the tables before, even without a match (a `LEFT JOIN`). Two things to know then:

- A condition on the joined table leaves these rows out again. Rowdeo says so under the SQL.
- ClickHouse fills the missing columns with `0` or an empty text rather than `NULL`, unless they are `Nullable`, and a count counts them.

The same table can come twice: the second one is called `orders_2`.

## Columns, groups and sorts

Tick the columns to show. With none, the query shows them all. The arrow of a column moves it up.

Next to a column, choose what to show of it: its values as they are, a count, a count of distinct values, a sum, an average, a minimum or a maximum. Only what makes sense for its type is there. **Number of Rows** counts the rows.

As soon as something is counted or summed, the other columns become the groups, and the page says what a row stands for: *One row for each customers.name.*

**Add Sort** sorts by what is shown. **Rows at most** is 100 at first. Empty it for no limit.

## Conditions

The funnel of a column opens the same choices as [the filter of a table](Filters). A row must meet all the conditions. For an `OR`, or a condition on a sum, open the query in the editor.

## Run it

- **Run** shows the rows under the editor, like any query: same [read-only rules](Security), same history, same **Cancel**. `⌘⏎` or `Ctrl+Enter` does it too.
- **Open in Editor** puts the SQL in a new file, connected to the same database.

**It goes one way.** The builder writes SQL and never reads any: what you change in the editor does not come back to the page. The page is not saved either, so keep the query in [the library](History-and-Library) if you need it again.
