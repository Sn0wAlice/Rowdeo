# Export rows

Rowdeo writes rows to a file as they come from the server. The export of a million rows takes little more memory than that of a hundred. It writes nothing to your database.

## Where to start

| To export | Do this |
| --- | --- |
| A whole table or view | Right click it in the tree, then **Export…** |
| The rows of a table tab | **Export…** at the bottom of the tab. All the rows that match the filter are written, loaded or not, in the order you sorted them. The search box does not count. |
| The results of a query | **Export…** above the results. It writes the loaded rows and does not run the query again. |
| A query, straight to a file | **Rowdeo: Export Query to File…**, in the command palette or in the menu next to the run button. The file, or the selection, runs and its rows never go through the grid. It asks the same questions as a run: [parameters](Run-Queries#parameters) and a [forgotten `WHERE`](Run-Queries#a-forgotten-where). |

Then choose a format and a file. VS Code asks before it replaces one.

**Cancel** stops the query on the server too. The file only gets its name once it is complete: after a cancelled or failed export there is no new file, and the one you wanted to replace is untouched. If your computer stops in the middle, a hidden file named `.rowdeo-….part` may stay in the folder. You can delete it.

## Formats

| Format | What to know |
| --- | --- |
| CSV | In UTF-8, with a header. `NULL` is an empty field and an empty text is `""`, as PostgreSQL does it. Many programs read both as empty. |
| CSV for Spreadsheets | The same, with an apostrophe before each value that a spreadsheet would run as a [formula](#formulas). |
| Excel | See [below](#excel). |
| JSON | One object per row. Numbers of more than 15 digits are written as texts, because most programs that read JSON would round them. When two columns have the same name, the second becomes `name_2`. |
| Parquet | See [below](#parquet). |
| Web Page | See [below](#web-page). |
| Markdown | A table, with `NULL` in italics. |
| SQL `INSERT` | In the SQL of the database, 500 rows per statement. What is true of [copied SQL](Copy-Rows#sql) is true here. |

### Formulas

A spreadsheet runs a value that starts with `=`, `+`, `-` or `@` as a formula, even one that somebody else typed in your database. Negative numbers are safe.

CSV keeps values as they are, and Rowdeo then tells you how many a spreadsheet would run. If the file is for a spreadsheet, choose **CSV for Spreadsheets** or **Excel**: in an Excel file they are texts, and never run.

### Excel

- Numbers, booleans and dates are real ones. Excel keeps 15 digits: longer numbers are written as texts, whole.
- Dates before March 1900, and times with a time zone, are texts too: Excel has neither. Times are shown to the millisecond.
- `NULL` and an empty text both look like an empty cell.
- A sheet holds 1,048,576 rows. The next ones go to a second sheet, and so on.
- A cell holds 32,767 characters. If a text is longer, the export stops and says so, rather than cutting it.

### Parquet

Each column gets the narrowest type that holds all its values exactly:

| Values | Type |
| --- | --- |
| Integers | `INT64`, or a decimal when they are bigger |
| Decimals | `DECIMAL`, up to 38 digits |
| Floats | `DOUBLE` |
| Booleans, dates | `BOOLEAN`, `DATE` |
| Times | `TIMESTAMP` in microseconds, in UTC when the values have a time zone |
| All others | Text |

If one value of a column does not fit, such as `infinity` among dates, the whole column is text. So two exports of a table may have different types.

To choose the types, Rowdeo first writes the rows to a temporary file. It needs the room for it on your disk, and removes it at the end.

### Web page

One file that opens in any browser, offline too: it loads nothing and sends nothing. Search all the rows, click a header to sort, move with the arrows, and press `Enter` or double click to see a whole value.

The browser reads all the rows at once. A million short ones take a few seconds to open; beyond that, choose another format.

Anyone who gets the file gets all its rows, searched or not.

## Limits

- **One result per file.** If a query has several results, select one statement. Statements without rows, such as `SET`, may come before it.
- **No order unless you ask for one.** A table that you did not sort is written in the order that the server gives, which may change from one export to the next.
- **Save your changes first.** A table tab with unsaved changes does not export: they are not in the table yet.
- **On a read-write connection, an exported query can change data**, as when you run it.
- With VS Code connected to another machine, the file is written on that machine.
