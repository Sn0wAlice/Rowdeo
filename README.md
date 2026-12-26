# Rowdeo

A VS Code extension to browse and query PostgreSQL, MySQL, MariaDB, ClickHouse, SQLite and their cousins. Read-only by default.

What it does for its users is in [extension/README.md](extension/README.md), which is also its Marketplace page. The documentation is in the [wiki](https://github.com/Sn0wAlice/Rowdeo/wiki), written in [wiki/](wiki).

## Develop

You need Rust 1.89, Node 24, Docker and VS Code.

```bash
# Test databases, on this machine only.
docker compose -f testdata/postgres/compose.yml up -d --wait
docker compose -f testdata/mysql/compose.yml up -d --wait  # MySQL, MariaDB and TiDB
docker compose -f testdata/clickhouse/compose.yml up -d --wait
docker compose -f testdata/sqlite/compose.yml up -d --wait # libSQL and PocketBase
cargo run -p rowdeo-sqlite --example testdata              # the SQLite file
cargo run -p rowdeo-duckdb --example testdata              # the DuckDB, CSV, Parquet, Excel, Avro and Arrow files
cd extension
npm ci
npm run build:dev             # Rust binary, webviews and extension
```

Open the repository in VS Code and press F5. The debug window already has connections to the test databases, and `testdata/samples` has queries to try.

The other databases start one at a time, by their name in the `compose.yml` of `testdata/postgres` or `testdata/mysql`: some need several GB of memory. For example, `docker compose -f testdata/postgres/compose.yml up -d --wait timescaledb`.

## Check

```bash
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace        # needs the databases above; the others are ignored
node scripts/check-wiki.mjs   # links of the wiki
cd extension && npm run check # needs `cargo build` too
```

A new database starts with [docs/drivers.md](docs/drivers.md).

## Package

```bash
cd extension && npm run package
```

This makes a `.vsix` for the platform you are on. Install it with `code --install-extension <file>`.
