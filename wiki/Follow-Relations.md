# Follow relations

From a row, go to the rows it is linked to in other tables: the customer of an order, or every order of a customer.

## Go to the related rows

In a table tab, a column that is part of a link has an icon next to its name. Hover over the name to read where it leads.

- Point at a row, or select one of its cells, and choose the arrow in the cell.
- Or press `F12`, or choose **More**, then **Related Rows…**, at the bottom of the tab. From a column without a link, you get every link of the row.

When there are several, choose from the list. It says which tables this row refers to, and which ones refer to it.

The rows open in a tab named after their table, with **(filtered)**. Its `WHERE` holds the condition, so you can read it, change it or clear it. The next rows you follow into that table use the same tab, unless it has changes that are not saved.

A key made of several columns is followed whole. Where one of them is `NULL`, the row is linked to nothing.

## Declared or guessed

An arrow means that the link is a foreign key declared in the database.

A question mark means that nothing declares it. Rowdeo guessed it from the names: `customer_id`, or `customerId`, may lead to the `id`, the `_id` or the `customer_id` of a table named `customer` or `customers`. It only guesses inside one schema, between columns of the same kind, and where no key is declared. A guess can be wrong, so it always goes through the list, which says so.

## What each database allows

| Database | Links |
| --- | --- |
| PostgreSQL, TimescaleDB, CockroachDB, YugabyteDB, Greenplum, H2 | declared and guessed |
| MySQL, MariaDB | declared and guessed |
| SQLite, PocketBase, libSQL, Cloudflare D1 | declared and guessed |
| SQL Server, DuckDB | declared and guessed |
| TiDB, ClickHouse, QuestDB, RisingWave, data files | guessed only |
| MongoDB, Percona Server for MongoDB | guessed only, [also from the type `objectId`](MongoDB#relations) |
| SingleStore, Apache Doris, StarRocks | none yet |

Links are read when the tab opens. If you add a foreign key, close the tab and open it again.
