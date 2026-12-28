# Adding a driver

A driver is one crate for one protocol. It serves one or more products: the databases that speak that protocol, each with its own entry in the connection form. The extension knows none of them by name. It builds the form, the tree and the test connections from what the driver declares.

`crates/rowdeo-postgres` is the model to follow, `crates/rowdeo-clickhouse` the one for a database without row keys.

## What to write

| Where | What |
|---|---|
| `crates/rowdeo-<driver>/` | The `Driver`, `Session`, `Execution` and `Canceller` traits, and `PRODUCTS`. Dependencies that only this driver needs go in its own `Cargo.toml`. |
| `crates/rowdeo-<driver>/tests/` | `rowdeo_testkit::check` once per product, plus tests for its own types and oddities. |
| `testdata/<driver>/compose.yml` | The real servers. Project name `rowdeo-<driver>`, ports on 127.0.0.1 from the range below, a healthcheck that waits for the test data. A driver for files needs none. |
| `testdata/<driver>/connections.json` | The connections of the debug window: `driver` (the product id), `name`, `port`, `database`, or `file` relative to this folder. User `rowdeo` and password `rowdeo_dev`, unless the server imposes others: `user` can be set. |
| `testdata/samples/<driver>.sql` | A few queries to try by hand. |
| `wiki/<Database>.md` | One page per database, like `wiki/PostgreSQL.md`: ports, how read-only holds, what can be edited, known limits. |
| `extension/media/drivers/<product>.svg` and `-off.svg` | The logo, and its grey version. Free sources only, noted in the README of that folder. |

Two lists get one line each: `crates/rowdeo-sidecar/src/drivers.rs` and the dependencies in `crates/rowdeo-sidecar/Cargo.toml`.

Nothing else is shared, so nothing else should change. If the core, the test bench or the extension is in the way, say what is missing and why instead of changing it: other drivers are being written at the same time. The READMEs, `CLAUDE.md`, `package.json` and the lists of `wiki/Home.md` and `wiki/_Sidebar.md` are updated when the driver is merged.

## Rules

- **Say what is true.** `read_only: false` when the server cannot refuse writes for a connection, `tls_port: None` when it cannot do TLS. Never look for writes in the text of a query. A read-only mode that a statement can turn off must be backed by something that statement cannot undo, or it does not count. When the server refuses writes except for some rights of the user, `Session::gap` says which.
- **Test every product on a real server.** A compatible protocol is not proof: a product is in `PRODUCTS` only if its own server passes `check`. One that cannot is left out, with the reason.
- **Do not weaken `check`** to let a product through.
- **Rows come in batches** from the server. Never read a whole result first. An export asks for a table with `ALL_ROWS`: no `LIMIT`, and no order that the user did not ask for.
- **Cancelling stops the query on the server**, not only the wait for it.
- **`explore` is optional.** Without `Capabilities::explore`, the interface has no Explore. With it, `Scope` must be true, the cost bounded unless the user asks for every row, and `check` finds the rows of each filter.
- **The editor suggests names** from `introspect`. `Driver::syntax` says how they are quoted, `Session::location` where a table named alone is looked for (`check` compares it with the path of its table). The type of an enum column holds its values: `enum('a', 'b')`.
- **Copied rows become SQL** through `Driver::literal`, which writes a value for a column of a type, and `Session::target`, which gives the name, key and computed columns of a table, on a read-only connection too. `Driver::kind` says what a type holds: exports to Excel and Parquet turn numbers, booleans, dates and timestamps into real ones. When in doubt, answer `Text`: nothing is lost. Refuse a value that the grid does not show whole, and name in `Target::ambiguous` the columns whose text can be read in two ways. `check` runs the SQL it gets, and `rowdeo_testkit::copy_types` does it for every type: call it in the tests.
- **`Session::search` finds a text in a table.** It reads the catalog only, and returns the filter that finds the text as the grid shows it: `rowdeo_core::Search` joins the conditions, and leaves out the columns that cannot hold the text. Compare in any case, with the accents, and without wildcards. Columns that make no sense to search go to `unread`, never in silence. Set `Capabilities::search` once `check` and `copy_types` pass: they look for every value of every type.
- **`Session::filters` says what each column can be filtered by.** Return one `rowdeo_core::filter::Subject` per column, with the measure and the expression of `explore`, and `rowdeo_core::filter` writes the conditions. Set `equals` to false where `=` misses the value that the grid shows, such as a `float`. `day` is today in SQL, moved by some days: the server must evaluate it. Without `filters`, the columns have no funnel. Return them for a product once `check` and `filter_types` pass on its server.
- **`Session::relations` gives the links between tables.** Read the foreign keys, and the columns whose name ends with `id`, then let `rowdeo_core::relations` do the rest: both directions, keys of several columns, and guesses that are marked as such. Without it, the table tab has no links. Call `rowdeo_testkit::check_relations` in the tests before writing it: with `Capabilities::foreign_keys`, it expects declared keys.
- **`Session::definition` gives the statements that make a table or a view.** Take those of the server where it has them, or write them from its catalog, and say in a first comment what is missing. `rowdeo_testkit::check_definition` makes the table again from them, and expects the same ones.
- **`Driver::headings_are_text` is about the names of columns.** Return true when the server calls `SELECT a+1` with the very text of the expression: formatting then keeps its spaces. `rowdeo_testkit::check_layout` compares names and rows before and after, and `lay_out` checks whole scripts.
- **`Driver::place` reads a value for the map** of the row panel, if the database has points or shapes. `rowdeo_core::Place` reads WKB, WKT, pairs and what SQL Server stores: say which one a type has. X is the longitude. Only a system known to be in degrees may say so, and an unreadable value is an error, never an approximate shape. Call `rowdeo_testkit::check_places` in the tests.
- **`import` is optional.** With `Capabilities::import`, `Session::import` writes rows with bound values, on a connection of its own, and refuses a value that the server would store changed. `ImportPlan::all_or_nothing` must be true to the letter. A table made for an import goes away when it fails, also where `CREATE TABLE` ends the transaction (MySQL, CockroachDB, YugabyteDB). A time that ends with `+00` is in UTC, whatever the time zone of the session. `column_type` gives the types of a new table, all nullable, and `new_table` says where one goes, if it can. Add the product to the list of `crates/rowdeo-sidecar/tests/import.rs`. Where a failed import leaves rows, `Import::left` counts them, or says that it cannot be sure.
- **`actions` are optional.** `Capabilities::actions` lists the kinds of nodes that can be renamed, emptied and dropped. `Session::plan_action` writes the one statement that the user reviews, with notes on what else changes: check each on the server, and name what it does not check itself. Never write `CASCADE`, and refuse what would reach other tables without a word, as `ON DELETE` does in SQLite. The statement names the kind (`DROP VIEW`), so that the server refuses anything else. `Session::act` runs it, gives up after 10 seconds behind a lock, and is refused on a read-only session by the driver too. `Session::state` is what must not have changed since the review: `definition` by default, without what changes with the rows, such as the next automatic number of MySQL. Leave `Actions::NONE` for a product until `rowdeo_testkit::check_actions` passes on its own server.
- **`editor` is optional.** `Capabilities::editor` says what the form of a table offers: list only what the server does. `Session::design` reads a table, most often with `rowdeo_core::ddl::design` from the text of `definition`. What the form does not show goes in `other`, `computed` or `fixed`, as SQL that is never lost, and a table that cannot be read whole is refused. `Session::plan_design` gets the wanted table, compares it with `rowdeo_core::design::changes`, and returns every statement, `BEGIN` and `COMMIT` included, with what is lost. Types and defaults are SQL from the user: `fragment` refuses a second statement. `all_or_nothing` must be true to the letter: MySQL commits each statement. `Session::reshape` runs exactly what was reviewed, and counts what is done for good. Check values on the server where it would change them silently (ClickHouse). Leave `None` until `rowdeo_testkit::check_design` passes on its own server.
- **`diagram` is optional.** `Capabilities::diagram` says what holds the tables that `Session::overview` reads: a schema, a database or the connection. Read the columns of all of them with one query, and the keys of the whole schema with the one that `relations` already uses, never table by table. `rowdeo_core::diagram::tables` gathers the rows. Leave out views and partitions, and keep the empty tables. The core adds the guesses and the tables of other schemas. `check_relations` checks it, with the links it declares. Where nothing declares the columns, set `sampled`, and name in `unread` the tables that could not be read (MongoDB). Leave `None` until this passes on the server of the product.
- **`routines` are optional.** `Capabilities::routines` says what holds the procedures and functions, and whether they can be edited. `Session::routines` lists them apart from `introspect`, so that completion, search and comparisons do not see them. `Session::routine` gives the whole text, or an error: never a text with a part missing, unless `edit` is false and a comment says so. Its `state` also holds the settings that the server keeps with it. `Session::plan_routine` checks the name with `routine::header`, and gives every statement, with what else changes. `Session::replace` runs them: where the server has transactions, ask it there whether this very routine changed, since a name alone may lead to another. Where the old one goes first (MySQL), try the new text before, and put the old one back after a failure. `Session::call` writes a statement to complete, and never reads the text to guess whether it writes. Leave `None` until `rowdeo_testkit::check_routines` passes on the server of the product.
- **`migrations` needs no code in the driver.** `rowdeo-core/src/migrations.rs` finds the tables with `introspect` and reads them with `open_table`. Set `Capabilities::migrations` once `rowdeo_testkit::check_migrations` passes on the server of the product.
- **`activity` is optional.** With `Capabilities::activity`, `Session::activity` reads the sessions, the locks, the figures and the replication with `rowdeo_core::activity`. It leaves out the connection that reads, and never waits for a lock: reading the name of a table that changes can (SQL Server). What an account may not see is `None` with a note (`Activity::part`), never an empty list. `began` tells a session from a later one with the same number. `Running::ends` only holds what the server can really stop: a session, a statement, or both. `Session::plan_end` writes the statement and says what is lost, without running it; the core reads the session again, then calls `Session::end`. Declare it once `rowdeo_testkit::check_activity` passes on the server of the product, and try a real replica: no test does.
- **`Session::listen` is optional.** With `Capabilities::listen`, it returns the messages of some channels as rows without an end, on a connection of its own that cannot write. It returns once the server confirms that it listens, creates nothing there, and always reads what comes, so that a slow reader never holds the server back: the messages left out show as a gap in their numbers. Call `rowdeo_testkit::check_listen` in the tests.
- **`backup` is optional.** With `Capabilities::backup`, `Session::contents` says what a backup holds and leaves out, and `Session::backup` writes it. Never call it complete when it is not. Write through `rowdeo_core::backup::NewFile`, which never replaces a file and leaves nothing after a failure, then read the new file again to say what is in it.
  With `Capabilities::restore`, for a server, `Session::archive` reads a backup without running any of it, and `Session::restore` puts it in a new database, removed after a failure. Run official tools with `rowdeo_core::tool` only, with no secret in the arguments, the environment or a file, and TLS checked with `trusted_roots`. If the server hides from an account what it may not see, say so in `Contents::warning`: the tool will not.
- **`Driver::dialect` says how SQL is read**: quotes, comments, escapes. `rowdeo_core::lex` cuts the text with it, to split a script, find the parameters and warn about a missing `WHERE`. It only helps the user: nothing that protects data may depend on it.
- **Linked blocks need no code either.** `rowdeo_core::list` gives a list of values to `IN (:ids)`, through `Session::parameters` and `Execution::start_with`. Set `Capabilities::lists` once `rowdeo_testkit::check_lists` passes on a real server: each value must find its row, and no other.
- **The query builder needs no code in most drivers.** `rowdeo_core::compose` writes the `SELECT` with the quotes of the driver and the conditions of `Session::filters`. Set `Capabilities::builder` once `rowdeo_testkit::check` and `check_relations` pass with it: they run its queries. If a connection cannot read every table it lists, `Session::reach` refuses them with a clear message (PostgreSQL and its other databases). If a `LEFT JOIN` gives something else than `NULL` where nothing matches, `Driver::unmatched` says it (ClickHouse).
- **`Session::explain` is optional.** With `Capabilities::explain`, it returns the ways to ask for a plan, the best first; `rowdeo_core::plan` runs them and works out the shares. Declare it only once `rowdeo_testkit::check_plans` passes on a real server, and `Capabilities::measure` apart: measuring really runs the statement, writes included, so a read-only session must refuse the same things as in `query`. If the server may run functions to make an estimate, set `Capabilities::planning_runs`. Values stay bound. A reader that does not understand the answer returns `None`, and the user gets the text: never guess a step or a number.
- **`Capabilities::transactions` is for servers that keep a transaction open while the user thinks.** `Execution::transaction` asks the server where it stands, and never guesses: some errors roll back on their own, and some statements commit (`Driver::commits`). An `Execution` must work again after an error, since its connection is kept. `check` then opens, commits, rolls back and drops transactions. Leave it out where the server ignores `BEGIN` or forgets idle connections.

- **`Session::parameters` finds the `:name` of a statement**, and `Execution::start_with` runs it with their values, bound. Rows must come out as the same text as with `start`, one batch at a time, and leave the transaction of the user as it was. `lex::bind` puts the marks of the database in place of the names. If the database has parameters of its own, use those. `check` tries them as soon as `parameters` finds one: return none for a product until it passes on its server.
- **An `Error::Server` has the line of the mistake** when the server gives it, counted in the statement. The sidecar moves it to its place in the script.
- **A comparison writes through `Session::preview` and `apply`**, like the table tab, with up to 5,000 changes at once. `Editing::all_or_nothing` tells the user what stays after an error: it must be true to the letter. Two databases never write a value the same way, so accept a number or a time that is only written differently. Add the product to the lists of `crates/rowdeo-sidecar/tests/compare.rs` and `combine.rs`: joins read values in the same way.
- **Values travel as text**, with every digit. Test the largest integers and decimals, NULL against the empty text, dates out of the usual range, and binary data.
- **Errors never hold a password**, an address with a password in it included.
- Prefer a client written in Rust. One that needs a library installed by the user is not acceptable; one that bundles C or C++ is, if there is nothing else. Check its licence, its last release and its version before choosing it.

## Test servers

Docker has about 8 GB here, shared by everyone. Start one product at a time and stop it afterwards:

```bash
docker compose -f testdata/<driver>/compose.yml up -d --wait <service>
cargo test -p rowdeo-<driver>
docker compose -f testdata/<driver>/compose.yml stop <service>
```

Only touch the containers of your own project.

| Driver | Products | Ports |
|---|---|---|
| `postgres` | PostgreSQL, TimescaleDB, YugabyteDB, CockroachDB, Greenplum, QuestDB, RisingWave, H2 | 55400-55499 |
| `mysql` | MySQL, MariaDB, TiDB, SingleStore, Doris, StarRocks | 55500-55599 |
| `sqlite` | SQLite, libSQL, PocketBase, Cloudflare D1 | 55600-55699 |
| `sqlserver` | SQL Server | 55700-55799 |
| `duckdb` | DuckDB, DuckLake, Iceberg, CSV, Excel, Parquet, Avro, Arrow | 55800-55899 |
| `oracle` | Oracle | 55900-55999 |
| `firebird` | Firebird | 56000-56099 |
| `exasol` | Exasol | 56100-56199 |
| `http` | Trino, Hudi (through Trino), Druid, Pinot, InfluxDB | 56200-56299 |
| `hive` | Hive, Impala | 56300-56399 |
| `spanner` | Google Spanner | 56400-56499 |
| `ignite` | Ignite, GridGain | 56500-56599 |
| `db2` | IBM DB2, Derby | 56600-56699 |
| `mongodb` | MongoDB, Percona Server for MongoDB | 56700-56799 |
| `clickhouse` | ClickHouse, Timeplus Proton | 59000-59099 |

PGlite was left out because it ignores cancellation, and immudb because `SELECT NULL` makes `tokio-postgres` panic.

This is the plan, not what works today: that is in `PRODUCTS`. The databases that are not SQL come after these. They need a decision first on what a query, a filter and a table are for them.

`crates/rowdeo-mongodb` is the first of them. `Syntax::language` tells the interface what is written in the editor and in the filter, and to leave out what only means something in SQL. Statements and filters stay texts, which the driver reads itself. `check` writes SQL, so the tests of that crate ask the same things in its language. Where a filter is not SQL, `Driver::condition` writes the one of a column and of a link, and `Driver::keep` says what the history may hold, with `keep::sort_out`. `Driver::effect` says what to ask before a statement, and whether it counts what it writes. Where rows do not all have the same fields, `Batch::missing` says which cells are not even null. The columns of the first page then come back with the next ones (`open_next`) and with the changes (`preview_shown`, `apply_shown`), and `Editing::types` says which can be changed. An import then gets the cells that are no field (`Import::leave_out`), writes its own review (`Import::review`) and keeps the types of another such database (`Session::same_type`). `explore` gives the types of each field, `missing` and `null` among them. A connection may be to several servers: `Driver::service` names the DNS records that list them, which adds fields to the form (`ConnectConfig::cluster`), and `Driver::address` cuts a pasted address into fields. `src/lookup.ts` asks the DNS, since Node already reads the settings of each system, and the driver judges the answer. The guard of read-only is checked on each new connection, which may reach another member. FerretDB and DocumentDB were left out: they ignore what keeps a connection read-only.

## Done when

- `cargo fmt --all --check`, `cargo clippy --workspace --all-targets -- -D warnings` and `cargo test -p rowdeo-<driver>` pass, with each product started.
- `npm run check` passes in `extension/`.
- Each product was opened in VS Code: tree, table tab, query, cancel, and an edit if it can write.
- The report says what works, what was tested on which version, what was left out and why.
