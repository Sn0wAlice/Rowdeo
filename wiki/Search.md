# Search a database

Find a value when you do not know which table holds it, or find a table or a column by its name. To open a table whose name you know, [Go to Table or Routine…](Browse-Tables#go-to-a-table) is faster.

## Start a search

Choose the plain magnifying glass at the top of **Connections**, then a connection. To look in one database or schema only, right-click it and choose **Search Database…**. The command **Rowdeo: Search Database…** does the same from the palette.

Type the text, then choose:

- **Search names and values** looks at the names of tables, views and columns, and in their rows.
- **Search names only** reads no rows. It is quick, even on a very big database.

The text can be anywhere in a value. Upper and lower case are the same, accents are not, and `%` or `_` have no special meaning. A number is found by its digits: `42` finds `42` and `1420`.

## Read the results

They come in the **Search** view, under your connections, while the search goes on. Under each table, you see the columns whose name matches, then the values that match, with the name of their column.

Choose a table or a value to open its rows in a tab. The `WHERE` of the tab holds the condition, so you get every row that matches, and you can change it.

The arrows and `Enter` work as in any tree of VS Code. The cross at the top of the view forgets the results. They are kept in memory only, and are gone when the window closes.

## What it costs

A search by value reads whole tables, because no index helps to find a text in the middle of a value. To protect your server:

- three tables are read at a time, never more;
- each one has 10 seconds, then Rowdeo stops its query on the server;
- the search stops at 20 rows for each table. The tab you open has them all.

On a big production database, search in one schema, or by name.

**Stop Search**, the square at the top of the view, stops the queries on the server too.

## What was not read

The line above the results says how many tables were searched. When some could not be read in full, they are in **Not read in full**, at the end of the list, with the reason: not finished after 10 seconds, or the error of the server. A table can be there and in the results too, for its name. Choose it to open it with the same condition, without the limit of 10 seconds.

Some columns are never read, and the line says how many:

- binary values, and columns that are only true or false;
- in ClickHouse, the tables of the `system` database, whose names are still searched;
- in MongoDB, [some types of values](MongoDB#search), depending on the version of the server.

A few values can hide from a search:

- In SQLite, PocketBase, libSQL and D1, only the letters `A` to `Z` are the same in both cases: `é` does not find `É`.
- MariaDB writes very small numbers without an exponent, and TiDB all of them: `1.5e-10` is found as `0.00000000015`.

## What each database allows

Every database can be searched, except Greenplum, SingleStore, Apache Doris and StarRocks for now.
