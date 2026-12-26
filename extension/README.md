# Rowdeo

Rope in your data. Browse and query PostgreSQL, ClickHouse and SQLite without leaving VS Code.

Rowdeo is in preview.

## Get started

1. Open the Rowdeo view in the activity bar and choose **Add Connection**.
2. Fill in the form, then **Test Connection** and **Save**.
3. Open a `.sql` file and press `Cmd+Alt+Enter` on macOS, or `Ctrl+Alt+Enter` elsewhere. Rowdeo asks which connection to use the first time.

## What it does

- **Connect.** PostgreSQL, ClickHouse, SQLite, PocketBase and libSQL.
- **Browse.** Databases, schemas, tables, views and columns, in a tree.
- **Look.** Click a table to see its rows. Filter with your own `WHERE`, sort by a column, search what is loaded; more rows load as you scroll.
- **Explore.** See a table as a dashboard: totals, a chart per column and what stands out. Click a value to filter by it.
- **Edit.** On a read-write connection, double-click a cell to change it. Add, duplicate or delete rows, undo what you regret, then review the SQL before anything is written. PostgreSQL and SQLite save all the changes or none. On PostgreSQL, updating and deleting need a primary key; ClickHouse has none, so rows can only be added there.
- **Query.** Run a whole `.sql` file or just the selection. Several statements give several results.
- **Handle big results.** Rows load in batches and the grid only draws what you see. Loading pauses after a million rows; change that with `rowdeo.results.maxRows`.
- **Stop for real.** Cancelling a query stops it on the server too.
- **Keep every digit.** Big integers, decimals and dates are shown without losing precision.

## Safe by default

- Connections are read-only unless you say otherwise. The database enforces it. libSQL cannot, so its connections are always marked read-write.
- Connections that can write are marked `RW`, and their tables and results say **Read-write**.
- Passwords are kept in your system's secret storage, never in the settings.
- TLS certificates are checked. Turning encryption off is a choice you make for each connection.
- No telemetry.
- Rowdeo stays off in workspaces you have not trusted.

## Credits

Interface icons: [Codicons](https://github.com/microsoft/vscode-codicons) by Microsoft, under [CC BY 4.0](https://creativecommons.org/licenses/by/4.0/).
