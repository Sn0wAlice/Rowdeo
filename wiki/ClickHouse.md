# ClickHouse

| | |
| --- | --- |
| Port | 9000, or 9440 with TLS: the native protocol, not HTTP (8123 or 8443) |
| Edit rows | add only |
| Read-only | enforced by the server |

## Read-only

Each session is set to `readonly = 1`. The looser `readonly = 2` would still let `INSERT INTO FUNCTION file(...)` through, so Rowdeo does not use it.

The price is that a read-only session cannot change any setting, not even in the `SETTINGS` clause of a query. For those queries, use a read-write connection.

## Browsing

Databases show the space they take on this server, and tables their engine, rows and size. The hidden tables that store materialized views are left out.

A table without `ORDER BY` has no order of its own. As its rows load page by page, some may then be repeated or missed: sort by a column, or run a query instead.

## Parameters

[Parameters](Run-Queries#parameters) are written the way of ClickHouse, with a type: `{name:Type}`. Rowdeo asks for their values when the query runs.

```sql
SELECT * FROM events WHERE user_id = {user:UInt64} AND day IN {days:Array(Date)}
```

Lists are written `[1, 2]`, with quotes around texts and dates. `NULL` needs a type that allows it, such as `Nullable(String)`. `Identifier` stands for the name of a table or a column. `:name` is not a parameter here: it already has other meanings.

## Exploring

[Explore](Explore-Tables) reads the whole table up to 10 million rows and 4 GB. Beyond, it reads a sample of about a million rows if the table was created with `SAMPLE BY`, and the first million in the order of the table otherwise. Views are read like the latter.

Large numbers of different values are estimates of the server, within about 1%. Above a million, frequent values are not looked for.

## Editing

Nothing in ClickHouse tells a row from its duplicates, so rows can be added but not changed or deleted. There is no transaction: if a row fails, those before it stay, and Rowdeo keeps the others in the tab.

ClickHouse silently stores something else when a value does not fit: 300 becomes 44 in a `UInt8`. Rowdeo asks the server to convert each value first, and refuses when what comes back is not what you typed. This also means writing values the way the server does, such as `2026-01-31 08:00:00` for a date and time.

## Known limits

- `Map`, `Variant` and `Dynamic` columns can be read but not written.
- Bytes that are not text are shown as `\xNN`, and cannot be written.
