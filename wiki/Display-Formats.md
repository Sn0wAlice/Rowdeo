# Display formats

Show a column as amounts, percentages, links and more. **Only the display changes**: your data, copies, edits, filters and exports keep the exact values.

## Choose a format

Select a cell of the column, then **More** and **Format…**: at the bottom of a table tab, or above the results of a query. Rowdeo offers the formats that fit the loaded values, each with an example.

| Format | What you see |
| --- | --- |
| Currency | `1234.5` becomes `€1,234.50`, in the currency you choose. Amounts are not converted. |
| Percent, where 1 is 100% | `0.25` becomes `25%`. |
| Percent, where 100 is 100% | `25` becomes `25%`. |
| Indented JSON | The cell stays on one line. Press `Space` to read the value on the side, one field per line. |
| Link | A button in the cell opens the page. |
| UUID | 16 bytes, such as `0x00112233…`, become `00112233-4455-…`. |
| Hexadecimal | `255` becomes `0xff`. For whole numbers only. |

The format is written next to the type of the column, so you always know that you are not looking at the raw value. To go back, choose **As It Is**.

## The exact value is never far

- **Nothing is rounded.** An amount with five decimals shows its five decimals.
- **A value that does not fit stays as it is**, such as a word in a column of amounts.
- Point at a cell to read the value of the server. `Space` shows it whole on the side, except for JSON, which is indented there.
- The [row panel](Row-Panel) and the cell being edited always have the exact value. So does [what you copy](Copy-Rows).
- [Filters](Filters) and **Search loaded rows** look for the exact value too: search `0.25`, not `25%`.

[Charts](Charts), [pivot tables](Pivot-Tables) and [Explore](Explore-Tables) do not use these formats.

## Links

Only addresses that start with `http://` or `https://` become links. They come from your database, where anyone may have written them: VS Code shows the whole address and asks before it opens one, unless you trust the site.

With the keyboard, press `Space` on the cell, then `Tab` to the link and `Enter`.

## UUID stored as bytes

The bytes are read in their order. MySQL can swap them, with `UUID_TO_BIN(id, 1)`, and so do the tools of Microsoft: the UUID shown is then not the one you expect. DuckDB and H2 write bytes in their own way, which this format does not read.

## How long it stays

- **In a table tab**, the formats are kept for the next time you open the table. They are in the storage of the extension on this computer, with the names of the columns and no value, and are deleted with the connection.
- **In the results of a query**, they stay as long as the query returns the same columns, until you close the window.
