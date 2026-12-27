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

## The last results stay

When you open a document again, its charts are there without a query, with the date, the time and the connection of their last run. If you have changed a query since, the block says so and keeps the old chart until you run it again.

These results are rows of your database, so Rowdeo keeps them out of your project:

- They are **never written in the `.rdeo` file or next to it**. You can commit and share the document without its data.
- They are in the storage that VS Code gives to Rowdeo on your computer, in files that only your user account can read. They are not encrypted.
- They take 50 MB at most for all your documents. The oldest ones go first.
- **Clear Results**, in the preview, deletes those of the document. **Rowdeo: Clear the Results of All Documents**, in the command palette, deletes them all.

A document that you rename or move starts without results. One that was never saved keeps none.

## Read-only

A document reads, whatever its connection allows. On a connection marked read-write, Rowdeo opens a separate read-only session, and the server refuses to change anything.

Some databases [cannot enforce read-only](Security#what-rowdeo-guarantees). Their blocks say **Read-write**, and Rowdeo shows you the connection and asks before it runs them. It also asks on ClickHouse when the user has rights that [read-only does not stop](ClickHouse#what-read-only-lets-through).

## Documents from someone else

Read the queries of a document you did not write before you run them: they run with your rights, on your databases.

The text itself is harmless. HTML is shown as text, scripts never run, and images are not loaded, not even those of your project. Links lead to web pages and mail addresses only: VS Code shows the whole address and asks before it opens one, unless you trust the site. Rowdeo stays off in a folder you have not trusted.
