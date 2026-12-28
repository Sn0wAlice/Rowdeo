# Development

## Run it

You need Rust 1.89, Node 24, Docker and VS Code.

```bash
# Test databases, on this machine only.
docker compose -f testdata/postgres/compose.yml up -d --wait
docker compose -f testdata/mysql/compose.yml up -d --wait  # MySQL, MariaDB and TiDB
docker compose -f testdata/clickhouse/compose.yml up -d --wait
docker compose -f testdata/mongodb/compose.yml up -d --wait     # MongoDB 9.0, 8.0 and 7.0, and Percona
docker compose -f testdata/sqlserver/compose.yml up -d --wait  # SQL Server takes 2 GB of memory
docker compose -f testdata/sqlite/compose.yml up -d --wait # libSQL and PocketBase
cargo run -p rowdeo-sqlite --example testdata              # the SQLite file
cargo run -p rowdeo-duckdb --example testdata              # the DuckDB, CSV, Parquet, Excel, Avro and Arrow files
cd extension
npm ci
npm run build:dev             # Rust binary, webviews and extension
```

Open the repository in VS Code and press F5. The debug window already has connections to the test databases, and `testdata/samples` has queries to try.

The other databases start one at a time, by their name in the `compose.yml` of `testdata/postgres` or `testdata/mysql`: some need several GB of memory. For example, `docker compose -f testdata/postgres/compose.yml up -d --wait timescaledb`.

The backups of PostgreSQL need no tool on your computer: set `rowdeo.postgres.toolsFolder` to the full path of `testdata/postgres/tools`, whose scripts run those of the test image. `testdata/postgres/linux.sh 16 17 18` tests them on Linux with these versions, with TLS and settings that must be ignored. For MySQL and MariaDB, use `testdata/mysql/tools` the same way, and `testdata/mysql/linux.sh mysql:8.4.13 mariadb:11.4`.

The tests of Cloudflare D1 need `wrangler`, the tool of Cloudflare, and no account: run `wrangler dev --ip 127.0.0.1 --port 55609` in `testdata/sqlite/d1`, then `cargo test -p rowdeo-sqlite --test d1 -- --include-ignored`. The real service keeps a table `_cf_KV` in each database, and refuses to describe it: to have it too, create it with `sqlite3` in the files of `.wrangler/state/v3/d1` while `wrangler` is stopped. It has no tokens and no quotas, so what depends on them must be tried on the real service.

`testdata/mongodb/linux.sh` tests MongoDB on Linux with a replica set of three members, TLS, client certificates and elections. It takes 2.5 GB of memory, and removes everything at the end.

## Check

```bash
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace        # needs the databases above; the others are ignored
node scripts/check-wiki.mjs   # links of the wiki
cd extension && npm run check # needs `cargo build` too
```

## Package

```bash
cd extension && npm run package
```

This makes a `.vsix` for the platform you are on. Install it with `code --install-extension <file>`.

DuckDB takes most of the time of a build, so packages link the one that its authors compiled: `scripts/duckdb.ts` downloads it from their release and checks its SHA-256. Everything else, tests included, compiles it from its sources. A new version of the `duckdb` crate needs new sums there. To try a package on your computer, unzip it and run `node scripts/try.ts <folder>/extension/bin/rowdeo-sidecar`.

The package holds the licences of the Rust libraries, collected by `scripts/licenses.ts`. The crate of DuckDB leaves out those of the code it contains: they are in `licenses/duckdb.txt`, to update from the DuckDB repository with each new version. Packaging stops if you forget.

The other platforms are built on GitHub: in **Actions**, start **Publish**. It makes a package for Windows and Linux (glibc 2.35 or newer), on x64 and arm64, and for macOS on arm64, and reads a file with the sidecar of each one on its own system, except the one for macOS: it is built on an Intel Mac, so try it on yours before you publish. The packages are kept with the run. A run that publishes nothing reuses the libraries compiled by the one before it, so it is faster. There is none for Alpine yet, nor for Intel Macs: `npm run package` makes one on such a Mac.

They are published only if you start it from `main` and tick a store: [Open VSX](https://open-vsx.org) or the [VS Code Marketplace](https://marketplace.visualstudio.com/vscode). First change `version` in `extension/package.json` and `Cargo.toml`, run `npm install` and `cargo check` so that both lock files follow, and say what is new in `extension/CHANGELOG.md`, which the stores show. A version can never be published twice. No token is stored: each store trusts `publish.yml`, in the `open-vsx` or `vs-marketplace` environment of the repository. This is trusted publishing, for [Open VSX](https://github.com/eclipse-openvsx/openvsx/wiki/Trusted-Publishing) and for the [Marketplace](https://code.visualstudio.com/api/working-with-extensions/publishing-extension).

## How it fits together

```mermaid
flowchart LR
  webviews["Webviews<br>form, table, results"] <--> host["Extension<br>TypeScript"]
  host <-->|"JSON-RPC on stdio"| sidecar["Sidecar<br>Rust"]
  sidecar --> drivers["Drivers<br>one crate per protocol"]
  drivers --> databases[("Your databases")]
```

| Folder | Role |
| --- | --- |
| `extension/` | The interface, and only that: no SQL and no database logic. |
| `crates/rowdeo-core` | What all drivers share: traits, errors, splitting of statements. |
| `crates/rowdeo-<driver>` | One crate per protocol, for one or more databases. |
| `crates/rowdeo-testkit` | What every database must pass, on a real server. |
| `crates/rowdeo-sidecar` | The process the extension starts. |
| `testdata/<driver>` | The servers, data and connections used by the tests and the debug window. |

Three choices explain most of the code:

- **The grid asks for each batch,** so the sidecar never holds a whole result, whatever its size.
- **Values travel as text or null.** A JSON number would lose digits.
- **Drivers say what their databases can do,** and the form and the tree follow. Nothing is simulated.

## Add a database

[`docs/drivers.md`](https://github.com/Sn0wAlice/Rowdeo/blob/main/docs/drivers.md) is the guide: what to write, the rules, and when it is done.

## Change this wiki

The pages live in [`wiki/`](https://github.com/Sn0wAlice/Rowdeo/tree/main/wiki) and are copied here when they reach `main`. A change in behaviour and its page belong in the same commit.

Link to a page by its name without `.md`, as in `[Security](Security)`, and add new pages to `_Sidebar.md`. Then check the links:

```bash
node scripts/check-wiki.mjs
```
