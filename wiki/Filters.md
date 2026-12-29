# Filter rows

A [table tab](Browse-Tables#the-table-tab) has one filter: the text after `WHERE`. On MongoDB it is [an object](MongoDB#the-table-tab). Write it yourself, let the columns write it for you, or do both. The server filters, so the whole table is searched. **Rows**, [**Explore**](Explore-Tables) and [**Export…**](Export-Rows) all use it.

## Filter a column

Point at the headers and choose the funnel of a column, or press `Alt+↓` (`⌥↓` on a Mac) on one of its cells or on its header. In Explore, each column has its funnel too. Then choose a condition:

| Column | Conditions |
| --- | --- |
| Text and other values | Is, is not, contains |
| Number | Is, is not, is between |
| Date and time | Today, yesterday, last 7, 30 or 365 days, between two days, and is or is not where the time is exact |
| Any | Is NULL, is not NULL |

- **Contains** does not mind capitals, and `%` or `_` have no special meaning.
- **Is not** keeps the rows where the column is `NULL`.
- **Is between** and **Between two days** include both ends. Leave one empty for no limit on that side.
- Some columns offer fewer conditions, because their values cannot be compared safely: a `float` that shows `0.1` is not equal to `0.1`.

For the rows with the same value as a cell, right-click it and choose **Filter by This Value**.

The funnel of a filtered column is filled. Choose it again to change the condition or to remove it.

## Periods

**Last 7 days** is today and the six days before it. The condition counts from the date of the server, so a filter saved today is still right next month. Today is the server's day, which can differ from yours around midnight: SQLite and QuestDB count in UTC.

## With your own WHERE

Each condition is added to the text of the `WHERE` field with `AND`, and what you had written goes in parentheses. You can read everything, and change it.

Once you change the text yourself, Rowdeo no longer knows which part belongs to which column. The funnels empty, your text stays as it is, and the next filter of a column is added to it.

Do not end your text with a `--` comment, or `//` on MongoDB: it would hide the conditions that follow.

On MongoDB, conditions are joined with `$and` instead.

## Save a filter

Choose the bookmark in the `WHERE` field, then **Save This Filter…**, and give it a name. The same bookmark lists the filters saved for this table: choose one to use it, or its bin to delete it.

Saved filters may hold personal values, such as a name or an address. They stay on this computer, in the storage of the extension: never in your settings, never in your project, and VS Code does not sync them. They are not encrypted. Removing the connection deletes them.

## Where it works

Every database has the filters of the columns, except TiDB, Greenplum, SingleStore, Apache Doris and StarRocks for now. The `WHERE` field and saved filters work everywhere.
