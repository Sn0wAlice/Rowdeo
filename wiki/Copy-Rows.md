# Copy rows

This works the same in the results of a query and in a table tab, on every connection. Copying writes nothing to your database.

## Select

| To select | With the mouse | With the keyboard |
| --- | --- | --- |
| Several cells | Drag, or `Shift` and click | `Shift` and the arrows |
| Whole rows | Click a row number, or drag over several | `Shift+Space` |
| Whole columns | Click a header in results, `Shift` and click for several | `Ctrl+Space` |
| Everything loaded | Click the top left corner | `Cmd+A`, `Ctrl+A` |

In a table tab, a click on a header sorts: use `Ctrl+Space` to select its column. `Escape` goes back to one cell.

The status line says how much is selected. Only loaded rows can be: scroll down to load more first.

## Copy

`Cmd+C`, or `Ctrl+C`, copies plain text, with a tab between the columns: it goes straight into a spreadsheet. One cell alone is copied whole, exactly as the server wrote it.

**Copy As…** asks for a format. It is above the results, at the bottom of a table tab, in the menu of the right click, and on `Cmd+Shift+C` or `Ctrl+Shift+C`.

| Format | What to know |
| --- | --- |
| CSV | With a header. `NULL` is an empty field and an empty text is `""`, as PostgreSQL does it. Many programs read both as empty. |
| JSON | One object per row. Numbers of more than 15 digits are written as texts, because most programs that read JSON would round them. When two columns have the same name, the second becomes `name_2`. |
| Markdown, HTML | A table, with `NULL` in italics. |
| XML | One `<column name="…">` per value, with `null="true"` for `NULL`. XML cannot hold most control characters: they become `�`. |
| `INSERT` | In the SQL of the database the rows come from, 500 rows per statement. |
| `UPDATE` | One statement per row, which finds it by its key. |
| `IN` list | For a single column: each value once, between brackets, ready to go after `IN`. |

### Formulas

A spreadsheet runs a value that starts with `=`, `+`, `-` or `@` as a formula, even one that somebody else typed in your database. Negative numbers are safe.

A CSV is copied as it is, so that nothing changes behind your back. If it holds such values, Rowdeo says how many and offers **Copy a Safe Version**, which puts an apostrophe before them. `Cmd+C` does not warn: check where rows come from before you paste them in a spreadsheet.

### SQL

- **The rows of a query have no table**: a query can join several, or none. `INSERT` then says `table_name`, for you to replace. Copy from a table tab to get the real name.
- **`UPDATE` is there only in a table tab**, when the table has a primary key and you selected something else than the key. SQLite and DuckDB tables without one use their `rowid`. ClickHouse has no key that tells a row from all others, so it never offers `UPDATE`.
- **Columns the server computes are left out** of `INSERT` and `UPDATE`, since nobody can write them.
- **`IN` never finds `NULL`**, so the list leaves it out and Rowdeo tells you. Add `OR … IS NULL` to your condition. On MySQL, a `FLOAT` rarely equals what is displayed: use a range instead.
- **Rowdeo refuses to copy a value as SQL** when the grid cannot show all of it, such as bytes that are not text. The message names the column.
- **Doris and StarRocks**: `ARRAY`, `MAP` and `STRUCT` columns cannot be copied as SQL, because their text does not say exactly what they hold. Select the other columns. Rows of a query do not tell these types from texts, so check them in the `INSERT`: StarRocks can turn such an array into `NULL` without an error.
- MySQL accepts `0000-00-00` as a date only if its SQL mode does. So does the copied `INSERT`.

Review the SQL before you run it, above all on another server: types and names may differ there.

### Changes not saved yet

Copying takes what you see, your changes included. **Copy As…** takes new rows only once they are saved: until then, only the server knows some of their values.

### Size

The clipboard takes up to 20 million characters. Beyond that, Rowdeo asks you to select less: [export the rows](Export-Rows) to a file instead.
