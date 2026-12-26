//! Builds the file of the debug window: `cargo run -p rowdeo-sqlite --example testdata`.

use std::{error::Error, fs, path::Path};

fn main() -> Result<(), Box<dyn Error>> {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testdata/sqlite");
    let file = folder.join("rowdeo.db");
    for suffix in ["", "-journal", "-wal", "-shm"] {
        fs::remove_file(folder.join(format!("rowdeo.db{suffix}"))).ok();
    }
    let sql = fs::read_to_string(folder.join("init.sql"))?;
    let connection = rusqlite::Connection::open(&file)?;
    connection.execute_batch(&format!("BEGIN; {sql} COMMIT;"))?;
    println!("{}", file.canonicalize()?.display());
    Ok(())
}
