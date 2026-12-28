# Documents

A `.rdeo` file is Markdown with charts of your own data. Write the text as usual, and add code blocks of type `rowdeo`: each one holds a query, and becomes a chart when you run it.

The file is plain text. It reads well without Rowdeo, and Git shows its changes line by line.

![A document on the left, and its preview on the right with a donut and an area chart](images/document.webp)

## Write one

Create a file whose name ends in `.rdeo`:

````markdown
# Sales

Orders come from three countries.

```rowdeo
connection: Shop
chart: donut
title: Orders by country

SELECT country, count(*) AS orders
FROM orders
GROUP BY country
```
````

A block has its settings first, one per line, then **an empty line**, then the SQL. `connection` is the name of one of your [connections](Connections), as the Connections view shows it. The file never holds an address or a password.

To see the document, choose the preview button in the top right corner of the editor, or press `Cmd+K V` on macOS and `Ctrl+K V` elsewhere. It opens next to the text and follows what you type.

## Run it

**Nothing runs by itself**, not even when you open the file: you choose when your database is queried. **Run** runs one block, and **Run All** runs them one after the other. The query of a block is always there to read, below its chart.

**Cancel** stops the query on the server too. Closing the preview does the same.

A block reads 10,000 rows at most, or about 2 million characters. The line above the chart says when there may be more. For big tables, let the database count: `GROUP BY` and `LIMIT` are faster, and make better charts.

## Settings

| Setting | What it does |
| --- | --- |
| `connection` | Name of the connection. The only one you always need. |
| `chart` | What to draw, from the list below. Without it, Rowdeo chooses. |
| `title` | Name of the block. |
| `x` | Column that goes across, or that names the bars and slices. The first one if you do not say. |
| `y` | Columns of numbers to draw, separated by commas. The other columns that hold numbers if you do not say. `rows` counts the rows. |
| `order` | For bars, pies and donuts: `largest` first, or as in the `rows`. |
| `name` | What the other blocks call this one, to [use its values](#use-the-values-of-another-block). |
| `values` | The values that this block takes from others. |

| Chart | What it draws |
| --- | --- |
| `bars` | A bar for each name, up to four columns side by side. |
| `lines`, `areas` | Up to four columns, across dates, numbers or names. |
| `pie`, `donut` | The share of each name. The total is in the middle of a donut. |
| `points` | A point for each row, from two columns of numbers. |
| `calendar` | A square for each day, darker when the number is larger. `x` is the first column of dates if you do not say. The rows of a day are added up, or counted when there is no number. |
| `number` | One value, in large: the first of the first row, or the one of `y`. |
| `table` | The rows themselves, up to 200. |

They are the [charts of the grids](Charts), and [read the same way](Charts#read-the-values), with the pointer or the keyboard.

This calendar only needs `SELECT created_at FROM orders`:

![A year of orders as a calendar, with a square for each day](images/calendar.webp)

A block draws one result. When something is wrong, in its settings or in its query, the block says what.

## Use the values of another block

A block can look for the values that another one found, even in another database. Give the first one a `name`, take a column of it with `values`, and write `IN (:ids)` in the query:

````markdown
```rowdeo
name: failed
connection: Shop

SELECT DISTINCT customer_id
FROM payments
WHERE status = 'failed'
```

```rowdeo
values: ids = failed.customer_id
connection: Support
title: Their open tickets

SELECT customer_id, subject
FROM tickets
WHERE closed_at IS NULL AND customer_id IN (:ids)
```
````

`values: ids = failed.customer_id, days = late.day` takes several lists. A name has letters, digits, `_` and `-`. A column whose name has a comma needs another one, with `AS`.

The block says which blocks it needs, and in which order they run, before you run anything. Running it always runs them first, to never look for old values.

- **Values are sent apart from the SQL**, never pasted into it. So they cannot be the name of a table, and `IN (:ids)` is the only place for them, alone between the brackets.
- **Each value counts once**, and **`NULL` is left out**: `IN` never finds it. The block says how many there were.
- **1,000 different values at most.** Above that, the block stops and says so. It never cuts a list. It also stops when the first block has more rows than a document reads.
- **With no value, the query does not run**, and the block says that there is nothing to look for. That is also true of `NOT IN (:ids)`.
- **When a block fails or is cancelled, those that need it do not run.** The others go on.
- **When a block runs again alone, the results made from its values are marked as old.**

A mistake in the links, such as two blocks with the same name or blocks that wait for each other, is written in the block, and nothing runs.

### Between two connections

Values that go from one connection to another leave a database for another one, whose server may keep them in its logs. So Rowdeo shows both connections, the columns and the queries, and asks before the first time. **Cancel** runs nothing at all.

It asks again as soon as one of these queries, the link or one of the connections changes, even if a connection keeps its name. Your answer stays on this computer, never in the file: whoever opens the document is asked too. **Rowdeo: Clear the Results of All Documents** also forgets these answers.

### Which databases

PostgreSQL, MySQL, MariaDB, ClickHouse, SQLite, PocketBase, libSQL, DuckDB and the data files can take values. Any database can give them. The others, such as MongoDB, SQL Server, TiDB or Cloudflare D1, cannot take any yet: their block says so.

- On ClickHouse, write the type of one value, as for its other parameters: `IN ({ids:UInt64})`.
- MySQL and MariaDB read any text as a number when they compare it with one: `abc` finds the rows with 0. Take a column of the same type.
- Bytes and bits cannot be sent. Neither can times with a time zone, to another type of database: write them as text in the first query, in the way that the second one reads.
- SQLite compares dates as texts: they must be written in the same way on both sides.

## The last results stay

When you open a document again, its charts are there without a query, with the date, the time and the connection of their last run. If you have changed a query since, the block says so and keeps the old chart until you run it again.

These results are rows of your database, so Rowdeo keeps them out of your project:

- They are **never written in the `.rdeo` file or next to it**. You can commit and share the document without its data.
- They are in the storage that VS Code gives to Rowdeo on your computer, in files that only your user account can read. They are not encrypted.
- They take 50 MB at most for all your documents. The oldest ones go first.
- **Clear Results**, in the preview, deletes those of the document. **Rowdeo: Clear the Results of All Documents**, in the command palette, deletes them all, and what you agreed to [send between connections](#between-two-connections).

A document that you rename or move starts without results. One that was never saved keeps none.

## Read-only

A document reads, whatever its connection allows. On a connection marked read-write, Rowdeo opens a separate read-only session, and the server refuses to change anything. On [Cloudflare D1](Cloudflare-D1#read-only), only the token decides: the blocks need a connection with a **D1 Read** token, and fail on a read-write one.

Some databases [cannot enforce read-only](Security#what-rowdeo-guarantees). Their blocks say **Read-write**, and Rowdeo shows you the connection and asks before it runs them. It also asks on ClickHouse when the user has rights that [read-only does not stop](ClickHouse#what-read-only-lets-through).

## Documents from someone else

Read the queries of a document you did not write before you run them: they run with your rights, on your databases.

The text itself is harmless. HTML is shown as text, scripts never run, and images are not loaded, not even those of your project. Links lead to web pages and mail addresses only: VS Code shows the whole address and asks before it opens one, unless you trust the site. Rowdeo stays off in a folder you have not trusted.
