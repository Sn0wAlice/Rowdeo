# Rowdeo

VS Code extension to browse and query databases: PostgreSQL, MySQL, ClickHouse, MongoDB, SQLite and the databases that speak their protocols now, others later. Commands are in `wiki/Development.md`.

## Architecture

- `extension/`: TypeScript, interface only. No SQL and no database logic here.
  - `src/`: extension host. `sidecar.ts` talks to the Rust process, `connections.ts` stores connections, `results.ts` runs queries.
  - `webview/`: connection form and results grid. `src/messages.ts` holds the messages both sides exchange.
- `crates/rowdeo-core`: the `Driver` trait, shared types and errors, the statement splitter. Nothing specific to one database.
- `crates/rowdeo-<driver>`: one crate per protocol, for one or more databases (`Product`). It declares them with their capabilities, and the extension builds its form from that; never simulate what a database lacks (ClickHouse has no foreign keys).
- `crates/rowdeo-testkit`: what every database must pass, against a real server.
- `crates/rowdeo-sidecar`: the process the extension starts. JSON-RPC 2.0 over stdio, one message per line; logs go to stderr only.

The grid asks for each batch (`query`, then `fetch` until done), so the sidecar never holds a whole result. Values travel as text or null: JSON numbers would lose precision. Each run has its own server connection.

`rowdeo-core/src/lex.rs` cuts SQL into tokens for all that reads it: the splitter, `:name` parameters, the warning about a missing `WHERE`. It helps the user and never protects data. Before a run, `src/launch.ts` asks for the `outline` of the script, then for what it needs: a confirmation, values. Those are bound by `Execution::start_with`, and only kept in memory. `webview/script.ts` lists the statements of a script; `webview/steps.ts` says what became of each, and is tested alone.

With auto-commit off (`src/transactions.ts`, for read-write connections only), the sidecar keeps the connection of an open transaction between two runs (`Manual` in `server.rs`): one for each session, dropped by a cancel, so the server rolls back. Its state always comes from the server (`Execution::transaction`). `src/manual.ts` holds the words, and is tested alone. A mark in the workspace storage lets the next window tell what became of a transaction whose window closed.

Edits in the table tab wait in the webview (`webview/edits.ts`) until the user has reviewed the SQL (`preview`), then `apply` runs the same changes with bound values. The driver finds the key itself, and refuses to write over a row that changed since it was read. ClickHouse silently alters values that do not fit (300 becomes 44 in a UInt8): its driver checks each one on the server first.

VS Code cannot keep a webview from closing, so the page tells `src/table.ts` each change (`pending`), which offers to reopen the tab with them and never writes them anywhere. `Edits.restore` only puts back those whose row is the same text as before. `webview/reviewing.ts` shows each value before and after, and is tested alone. The total of a table is only counted when the user asks (`Session::open_count`, on a query of its own).

The Explore view of the table tab (`webview/explore.ts`) draws what `explore` returns: the driver writes one statement per column, `rowdeo-core/src/explore.rs` says what they return, and they run like any query. `Scope` says which rows were read, and the page always shows it. `webview/stats.ts` turns the answers into words, and is tested alone.

The `WHERE` text of a table tab is its only filter. `Session::filters` says what each column can be filtered by, and `rowdeo-core/src/filter.rs` writes its condition; `webview/where.ts` joins them to what the user wrote, and is tested alone. `src/filters.ts` keeps saved filters in the storage of the extension, by connection: they may hold personal values.

`webview/display.ts` writes a value in the format of its column, and is tested alone. Only the cells and the panel of one value use it: everything else has the text of the server. `webview/formatter.ts` holds the formats of a grid; those of a table are kept by `src/byTable.ts`, like the saved filters.

The grid is transposed in `webview/viewer.ts` only when it draws and reads the arrow keys: everywhere else a row stays a row. `webview/toolbar.ts` holds the buttons that both grids share, `src/buttons.ts` the names of those that can be hidden. `src/preview.ts` says which table tab the next click replaces, and is tested alone; VS Code has no previews for webviews.

Links between tables come from `Session::relations` (`rowdeo-core/src/relations.rs`): declared keys, then guesses from the names, always shown as guesses. `src/follow.ts` offers them, and the driver writes the filter that the related tab opens with.

`src/search.ts` looks for a text in every table of a node, and is tested alone; `searchView.ts` shows it in a tree of VS Code. `Session::search` only writes the filter of one table (`rowdeo-core/src/search.rs`), which then runs like the one of any table tab. The view always says what was not read.

`src/complete.ts` decides what the SQL editor suggests, and is tested alone; `completion.ts` feeds it with `introspect`. What depends on the database comes from its driver: `Driver::syntax` (quotes, case), `Session::location` (where a table named alone is looked for), and enum values in the type of the column.

`src/formatting.ts` gives VS Code the edits that `rowdeo-core/src/layout.rs` writes (`layout` in the sidecar, without a connection). Only whitespace changes: the result is read again, and what differs in any other way, or is not known, stays as it was. `src/definitions.ts` goes to aliases, `WITH` names and tables (`define` in `complete.ts`, tested alone); the statements of a table come from `Session::definition` and open in a read-only document.

`src/plan.ts` opens the execution plan of one statement in a tab (`webview/plan.ts`; `webview/planning.ts` holds its words and keys, and is tested alone). `Session::explain` gives the statements to send, and `rowdeo-core/src/plan.rs` turns the answer into steps with their share. An estimate and a measure are two commands, since a measure runs the statement: always confirmed on a read-write connection. MySQL and MariaDB may run functions to make an estimate (`planning_runs`), so it goes through a read-only session first. The text of the server is always shown, and nothing is advised.

`src/builder.ts` opens the query builder (`webview/builder.ts`; `webview/building.ts` holds its state, and is tested alone). The page sends a `Draft`, and `rowdeo-core/src/compose.rs` writes the `SELECT` (`compose` in the sidecar): one way only, no SQL is ever read back. It runs like any query, so `Script` in `src/launch.ts` may have no file.

`src/history.ts` keeps what the results view ran, and `src/library.ts` what the user saves; both are tested alone, and `historyView.ts` and `libraryView.ts` show them. `src/shelf.ts` writes one file for each thing, in the storage of the extension, so windows never write in the same one. Before anything is written, `rowdeo-core/src/keep.rs` (`remember` in the sidecar) takes out the statements that look like they hold a secret: a list of what is allowed, which lowers a risk and guarantees nothing. Parameters and error messages are never kept.

MongoDB (`rowdeo-mongodb`) has a client of its own. `lex.rs` and `parse.rs` read statements written as in its shell, and never evaluate anything; `command.rs` turns them into BSON. `value.rs` makes rows of documents: the first batch gives the columns, and `(other fields)` holds what comes later and does not fit. `Syntax::language` tells the interface which words and choices to show, and `src/languages.ts` which language a file has. `find.rs` writes the filters and the search, `describe.rs` guesses the links and writes the definition, `keep.rs` sorts out what the history may hold. `src/completeMongodb.ts` is the `complete.ts` of this language, tested alone too. `write.rs` turns the statements that write into commands and says what became of them; `edit.rs` applies the edits of the table tab, in a transaction where the server has them. An update only matches the whole document as it was read. A field that a document does not have is `undefined` in the grid (`Batch::missing`), never null.

`webview/viewer.ts` is the grid of results and tables. `webview/selection.ts` says which cells are selected, and `src/copy.ts` copies them: the sidecar writes every format (`format.rs`), and the driver every value and name in SQL (`rowdeo-core/src/script.rs`). That SQL is text for the user; what Rowdeo runs has bound values. VS Code does not say which webview has the keyboard, so grids tell it (`rowdeo.gridFocus`).

`src/live.ts` opens the tab with the messages of some channels (`webview/live.ts`; `webview/heard.ts` holds its logic, and is tested alone). For the sidecar, `listen` is a query whose rows never end: `fetch` answers when there is a message, and `cancel` ends it. The driver (`rowdeo-postgres/src/listen.rs`) always reads the socket, since a listener that falls behind fills the queue of the server: it drops the oldest messages, and the gap in their numbers says so.

`src/export.ts` asks for a format and a file, then the sidecar drains an open query into it (`export`), one batch at a time: `export.rs` writes to a temporary file, renamed at the end, so a cancelled export leaves nothing. The rows of the results grid go through the same path (`rows`, then `push`). `format.rs` writes the texts, `excel.rs`, `parquet.rs` and `page.rs` the others. A table is read whole with `ALL_ROWS`.

`src/import.ts` picks a source and opens the import page (`webview/import.ts`); `webview/mapping.ts` matches the columns, and is tested alone. An import is an export the other way: the sidecar drains an open query into `Session::import`, one batch at a time (`import.rs`, which also converts what each database writes its own way). Data files are opened by DuckDB (`rowdeo-duckdb/src/data.rs`), and CSV values keep their text. The driver writes the types, the `CREATE TABLE` and the rows, says whether it is all or nothing, and removes a table it made when the import fails.

`src/compare.ts` opens the page that compares two tables or queries (`webview/compare.ts`; `webview/differences.ts` and `src/excerpt.ts` hold its logic, and are tested alone). The sidecar drains both queries (`compare.rs`), writes the values of both sides in the same way, and `rowdeo-duckdb/src/compare.rs` matches the rows by hashes with a secret key, in a DuckDB with little memory that spills to a private folder. Never rely on the order of a server. The sync is a list of `Change`, reviewed then applied like the edits of the table tab.

`src/combine.ts` opens the page that joins two sources or stacks several (`webview/combine.ts`; `webview/combining.ts` guesses the columns, and is tested alone). `src/sources.ts` picks, describes and reads the tables, queries and files of this page and of the comparison. The sidecar drains them (`combine.rs`), and matches rows as the comparison does. The result is an open query like any other, so the results grid reads, charts and exports it. Both use `rowdeo-duckdb/src/scratch.rs`: the DuckDB with little memory, and its private folder, locked while in use, so that the next one removes what a killed process left.

`src/backup.ts` opens the page that backs up or restores a database that is a file (`webview/backup.ts`). A backup is a database like the first one, so restoring is the same copy the other way, always into a new file (`rowdeo-core/src/backup.rs`). SQLite copies its pages itself. DuckDB has no such function: `rowdeo-duckdb/src/backup.rs` copies the bytes while it holds the file alone, since closing a file on Unix drops the locks that this process has on it.

PostgreSQL is backed up by its official tools, which the user installed: `rowdeo-core/src/tool.rs` finds and runs them, `rowdeo-postgres/src/backup.rs` says how. A restore fills a new database that the driver makes, and removes after a failure. `testdata/postgres/tools` runs the tools of the test image, and `testdata/postgres/linux.sh` tests all this on Linux with TLS.

MySQL and MariaDB are only backed up (`rowdeo-mysql/src/backup.rs`), each by its own tool: the file is a script, that nothing keeps in one database, so `Capabilities::restore` is false. The tool reads the password as an options file on its standard input. Always give `--ssl-ca`: without it, `mariadb-dump` accepts a server that it does not know. The file is counted again and compared with the server, and the page warns when the account may not see everything. `testdata/mysql` has the same `tools` and `linux.sh`.

`webview/panel.ts` is the panel with the selected rows as a form or as JSON, for both grids; `webview/record.ts` holds its logic, and is tested alone. The sidecar writes the JSON, as for a copy. A field drops its undo history once its text is kept: VS Code also runs the undo of the browser, which would write in another row.

`webview/plot.ts` is the chart of both grids, SVG by hand; `webview/chart.ts` holds its logic, and is tested alone. It draws the selection or the loaded rows, never asks the server, and always says which rows (`covers`). Numbers become floats to be drawn only: texts are the server's, and sums come from `webview/exact.ts`. Four colours at most, in an order that colour-blind people can tell apart in every theme.

`.rdeo` documents are Markdown whose `rowdeo` blocks are queries to draw. The text stays in the editor of VS Code, and `src/documents.ts` shows the preview next to it (a custom editor) and runs the blocks, one at a time, only when the user asks. `src/rdeo.ts` reads the blocks and finds the answer of each one; `webview/picture.ts` says what to draw, `webview/calendar.ts` where days go: these three are tested alone. The charts are `createChart` of `plot.ts`, as in the dialog of the grids. marked reads the Markdown in the extension host, and `webview/markdown.ts` turns its tokens into elements: no HTML string ever exists.

Blocks can take the values of others (`name`, `values`). `src/linked.ts` holds the order, the lists, what makes a result old and what the user agreed to send between two connections, and is tested alone. The agreement covers the texts, the link and both connections whole, and is checked again right before the values leave, since a connection may have been edited meanwhile. `rowdeo-core/src/list.rs` turns `IN (:ids)` into one parameter for each value, which the driver binds as usual.

Where there are no rows, the webviews show `webview/empty.ts`: a drawing from `scenes.ts`, what happened, and what to do next. The markup of a scene is its final state and `empty.css` animates the way there, so reduced motion loses nothing. While there is no connection, the `rowdeo.welcome` webview replaces the tree.

## Security rules

- Passwords live in `SecretStorage` only: never in settings, logs, process arguments or error messages.
- Read-only is the default and the server enforces it. Never decide it by reading the SQL. A database that cannot enforce it says so (`Product::read_only`) and its connections are shown as read-write.
  - PostgreSQL and its cousins: `default_transaction_read_only`, plus an open read-only transaction. CockroachDB only holds when it reads the past. RisingWave, QuestDB and H2 cannot enforce it.
  - MySQL and MariaDB: a read-only XA transaction with a random name, since a procedure can commit any other. TiDB, SingleStore, Doris and StarRocks ignore `READ ONLY`.
  - At connection, the driver checks that the server holds: the user may have chosen the wrong product.
  - ClickHouse: `readonly = 1`. With 2, `INSERT INTO FUNCTION file(...)` goes through. Even 1 accepts `BACKUP` and `UNDROP TABLE`: `Session::gap` tells when the user has the right, then the connection is "partly read-only" and documents, comparisons and joins ask first.
  - MongoDB: no session can be read-only, so `Client::run` puts `readConcern: majority` on each command, which the server refuses on writes, and ends each `aggregate` with a neutral stage, since it refuses `$out` and `$merge` before the end. Nothing else may send what the user wrote. `local` and `snapshot` protect nothing. In a transaction the server accepts that read concern on a write, so a guarded connection refuses to send one.
  - SQL Server: each statement is opened as a read-only cursor (`sp_cursoropen`), which only accepts one `SELECT`. A login or a transaction cannot be made read-only, and `ApplicationIntent` is only a hint.
  - SQLite: the file is opened read-only, and `VACUUM INTO` is refused while it runs. libSQL cannot enforce it.
  - DuckDB: the file is opened read-only, then external access, extensions and the settings themselves are locked. CSV and Parquet cannot enforce it: `COPY` may write over the file it may read. Rowdeo reads Excel, Avro and Arrow itself (`reader.rs`, `sheets.rs`), so DuckDB has no file at all and the same lock holds.
- A document may come from anyone. Its blocks run in a read-only session (`Connections.openReadOnly`), even on a read-write connection. Where nothing enforces it, the user confirms each run. The answers are production data: `src/cache.ts` keeps them in the storage of the extension, never in the project.
- Write access is explicit, set per connection and visible in the interface.
- A tool never runs through a shell, and gets an empty environment and home, so that no setting of the user changes the server or the account. Its password goes to its standard input. The sidecar leaves its terminal when it starts, or `pg_dump` would ask there. Its folder is a setting of the machine only: a project could name any program.
- Restoring a PostgreSQL archive runs its SQL with all the rights of the account: the page and the confirmation say so. Never read a `.sql` script: `psql` has commands that run programs here.
- Values are bound parameters; the driver escapes identifiers.
- TLS is verified by default. No silent fallback to plaintext.
- Webviews: strict CSP with a nonce, nothing remote, database content through `textContent` only.
- The extension stays off in untrusted workspaces. No telemetry.

## Interface

- `webview/base.css` holds the sizes, colours, buttons, fields and messages of every webview, `webview/ui.ts` the icons (codicons, bundled). Use them before writing a new rule.
- Colours are VS Code's (`--vscode-*`); red `#C8102E` is for the brand and the drawings only. Check dark, light and both high contrast themes: some variables do not exist in all of them.
- A message is an icon and words, its first line in colour. No tinted box, no bar on its left, no badge. Errors stay on screen, whole and selectable.
- One filled button per screen. The one next to it is `secondary`, those of toolbars are `quiet`. No button for what cannot be done now, or a disabled one if it comes and goes.
- Read-write is always said with a word and an open padlock, never by colour alone.
- In a status line, what happened comes first, in the text colour; time and connection follow, muted.

## Ways of working

- Everything is written from scratch. Do not read or copy the code, texts or assets of DBCode.
- `wiki/` is the user documentation, copied to the GitHub wiki from main. A change in behaviour updates its page.
- Read `docs/drivers.md` before writing or changing a driver.
- Test drivers against the real databases of `testdata/<driver>/compose.yml`, not mocks.
- No stubs or buttons for features that do not exist yet.
- Interface texts are in English: short and lively where nothing is at stake, plain for errors, warnings and buttons.
- Brand: white lasso R on `#C8102E`. Sources are in `branding/`; `extension/media/icon.png` is exported from `icon.svg`.
