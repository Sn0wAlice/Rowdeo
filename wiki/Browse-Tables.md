# Browse tables

## The tree

A connection opens on its databases, then schemas where the database has them, then tables, views and materialized views, then columns with their types. Tables show their size and number of rows when the server knows them; on PostgreSQL that number is an estimate.

**Refresh** at the top reads everything again. In the menu of an item, it reads only that item.

## The table tab

Click a table or a view to see its rows. The first 1,000 load, and more follow as you scroll. Each load is a query of its own: an open tab holds no lock and no transaction on your server.

![The tree on the left, and the rows of a table on the right](images/table.webp)

**Explore**, at the top, shows the same table as [a dashboard](Explore-Tables).

### Filter

Type a condition after `WHERE`, in the SQL of your database, and choose **Apply**:

```sql
amount > 100 AND name LIKE 'A%'
```

The server filters, so the whole table is searched. The funnel of a column writes the condition for you, by value or by period, and the bookmark keeps your filters: see [Filter rows](Filters).

### Sort

Click a column header to sort by it, again for the other direction, and a third time to go back to the order of the table. The server sorts, so this covers the whole table too.

### Search

**Search loaded rows** looks for a text in the rows already loaded, in every column and without minding capitals. It is instant but does not ask the server: the bottom of the tab says how many rows were searched. For the whole table, use `WHERE`; for every table, [search the database](Search).

### Related rows

From a row, [follow its foreign keys](Follow-Relations) to the rows of other tables, in both directions.

## The grid

- Drag the edge of a header to resize a column.
- Select a cell and copy it: you get the whole value, even when the cell shows only its start. Several cells can be [copied as CSV, JSON, SQL and more](Copy-Rows).
- **Export…** writes all the rows that match the filter [to a file](Export-Rows), loaded or not.
- Press `Space`, or double-click where cells cannot be edited, to open the value in a side panel.
- **Row**, or `Shift+Enter`, opens [the whole row on the side](Row-Panel).
- **Chart** draws the loaded rows, or the selected cells, [as bars, lines and more](Charts).
- **Pivot** groups and crosses them in a [pivot table](Pivot-Tables).
- **Format…** shows a column [as amounts, percentages, links and more](Display-Formats).
- `NULL` is written differently from a text, so it cannot be mistaken for one.

In a narrow tab, these buttons show only their icon: point at one to read what it does.

Unless you choose a format, values are shown as the server writes them, with every digit: large integers and decimals are never rounded.

On a read-write connection you can also [edit the rows](Edit-Rows).
