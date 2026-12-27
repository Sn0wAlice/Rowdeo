//! Copies a database file byte by byte while nobody can write to it, then lets DuckDB bring in
//! what waited next to it. `COPY FROM DATABASE` would write the database anew, and may lose some.

use std::{
    fs,
    io::{Read, Write},
    path::Path,
};

use duckdb::{AccessMode, Connection};
use rowdeo_core::{
    Error, Result,
    backup::{Contents, Copied, Copying, NewFile, beside, describe, error},
};

use crate::source::{Source, config};

/// Writes that are not in the main file yet. DuckDB has the last two during a checkpoint.
const SIDES: &[&str] = &[".wal", ".wal.checkpoint", ".wal.recovery"];
/// Between two looks at whether to stop.
const PIECE: usize = 1 << 20;

pub fn contents(source: &Source) -> Result<Contents> {
    let lease = source.open(&Default::default())?;
    let holds = holds(lease.connection()).map_err(|error| source.error(error))?;
    let leaves_out = [
        "Data files that its views read, such as CSV or Parquet",
        "Extensions, saved secrets and settings, which DuckDB keeps outside of the file",
    ];
    Ok(Contents {
        holds,
        leaves_out: leaves_out.map(str::to_owned).to_vec(),
        bytes: files(source.path(), source.path())
            .map(|(.., size)| size)
            .sum(),
        ..Contents::default()
    })
}

pub fn copy(source: &Source, to: &Path, copying: &Copying) -> Result<Copied> {
    let new = NewFile::create(to, SIDES)?;
    let lease = source.open_alone()?;
    let files: Vec<_> = files(source.path(), &new.path()).collect();
    let total = files.iter().map(|(.., size)| size).sum();
    let mut done = 0;
    let mut piece = vec![0; PIECE];
    for (from, to, _) in &files {
        // Closing this file also drops the lock of DuckDB, on Unix: nothing else may read it in
        // this process meanwhile, hence `open_alone`.
        let mut from = fs::File::open(from).map_err(error)?;
        let mut to = fs::File::create_new(to).map_err(error)?;
        loop {
            let read = from.read(&mut piece).map_err(error)?;
            if read == 0 {
                break;
            }
            to.write_all(&piece[..read]).map_err(error)?;
            done += read as u64;
            copying.reached(done, total)?;
        }
    }
    drop(lease);
    let holds = settle(&new.path()).map_err(|error| source.error(error))?;
    if SIDES.iter().any(|side| beside(&new.path(), side).exists()) {
        return Err(Error::Unsupported(
            "DuckDB could not bring the last writes into the new file".into(),
        ));
    }
    copying.reached(1, 1)?;
    let bytes = new.finish(Some(source.path()))?;
    Ok(Copied {
        holds,
        bytes,
        damage: None,
        ..Copied::default()
    })
}

/// The files of a database, where they go, and their sizes.
fn files(
    from: &Path,
    to: &Path,
) -> impl Iterator<Item = (std::path::PathBuf, std::path::PathBuf, u64)> {
    [""].iter().chain(SIDES).filter_map(move |side| {
        let from = beside(from, side);
        let size = fs::metadata(&from).ok()?.len();
        Some((from, beside(to, side), size))
    })
}

/// Leaves only one file, and says what is in it.
fn settle(path: &Path) -> duckdb::Result<Vec<String>> {
    let config = config()?.access_mode(AccessMode::ReadWrite)?;
    let copy = Connection::open_with_flags(path, config)?;
    copy.execute_batch("CHECKPOINT")?;
    let holds = holds(&copy)?;
    copy.close().map_err(|(_, error)| error)?;
    Ok(holds)
}

fn holds(connection: &Connection) -> duckdb::Result<Vec<String>> {
    const PARTS: [(&str, &str, &str); 7] = [
        (
            "duckdb_tables() WHERE NOT internal",
            "table, with its rows",
            "tables, with their rows",
        ),
        ("duckdb_views() WHERE NOT internal", "view", "views"),
        ("duckdb_indexes() WHERE true", "index", "indexes"),
        ("duckdb_sequences() WHERE true", "sequence", "sequences"),
        (
            "(SELECT DISTINCT database_name, schema_name, function_name FROM duckdb_functions()
              WHERE NOT internal AND function_type IN ('macro', 'table_macro')) WHERE true",
            "macro",
            "macros",
        ),
        ("duckdb_types() WHERE NOT internal", "type", "types"),
        (
            "duckdb_schemas() WHERE NOT internal AND schema_name <> 'main'",
            "schema besides main",
            "schemas besides main",
        ),
    ];
    let mut parts = vec![];
    for (from, one, many) in PARTS {
        let sql = format!("SELECT count(*) FROM {from} AND database_name = current_database()");
        let count: i64 = connection.query_row(&sql, [], |row| row.get(0))?;
        parts.push((count.unsigned_abs(), one, many));
    }
    Ok(describe(&parts))
}
