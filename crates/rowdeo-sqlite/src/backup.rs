//! Copies a file with the backup function of SQLite: page by page, as one moment of the database
//! even while other programs use it.

use std::{
    path::Path,
    sync::{Arc, atomic::Ordering::Relaxed},
    thread,
    time::Duration,
};

use rowdeo_core::{
    Error, Result,
    backup::{Contents, Copied, Copying, NewFile, describe},
};
use rusqlite::{
    Connection, OpenFlags,
    backup::{Backup, StepResult},
    config::DbConfig,
};

use crate::file::{File, error};

const SIDES: &[&str] = &["-wal", "-shm", "-journal"];
/// Between two looks at whether to stop.
const PAGES: i32 = 1000;
const RETRY: Duration = Duration::from_millis(20);

pub fn contents(file: &File, is_pocketbase: bool) -> Result<Contents> {
    let source = file.open(Arc::default(), Arc::default())?;
    let read = (|| {
        let size = "SELECT page_count * page_size FROM pragma_page_count, pragma_page_size";
        let bytes: i64 = source.query_row(size, [], |row| row.get(0))?;
        Ok((holds(&source)?, bytes))
    })();
    let (holds, bytes) = read.map_err(|e| error(e, true))?;
    let mut leaves_out = vec!["Changes that another program or tab has not committed yet"];
    leaves_out.extend(match is_pocketbase {
        true => [
            "Uploaded files, which PocketBase keeps in pb_data/storage",
            "Its logs, in pb_data/auxiliary.db",
        ],
        false => [
            "Other database files that your application opens with this one",
            "Functions that your application adds to SQLite, even if a view or a trigger calls them",
        ],
    });
    Ok(Contents {
        holds,
        leaves_out: leaves_out.into_iter().map(str::to_owned).collect(),
        bytes: bytes.unsigned_abs(),
        ..Contents::default()
    })
}

pub fn copy(file: &File, to: &Path, copying: &Copying) -> Result<Copied> {
    let new = NewFile::create(to, SIDES)?;
    let refused = |e| error(e, false);
    let source = file.open(copying.stopped.clone(), Arc::default())?;
    // Kept until the end: otherwise each write of another program starts the copy again.
    let snapshot = source.execute_batch("BEGIN; SELECT count(*) FROM sqlite_schema;");
    snapshot.map_err(|e| error(e, true))?;
    let flags = OpenFlags::SQLITE_OPEN_READ_WRITE
        | OpenFlags::SQLITE_OPEN_CREATE
        | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let mut copy = Connection::open_with_flags(new.path(), flags).map_err(refused)?;
    {
        let backup = Backup::new(&source, &mut copy).map_err(refused)?;
        loop {
            let step = backup.step(PAGES).map_err(refused)?;
            let progress = backup.progress();
            let total = u64::try_from(progress.pagecount).unwrap_or(0);
            let left = u64::try_from(progress.remaining).unwrap_or(0);
            copying.reached(total.saturating_sub(left), total)?;
            match step {
                StepResult::Done => break,
                StepResult::More => {}
                _ => thread::sleep(RETRY),
            }
        }
    }
    drop(source);
    let (holds, damage) = check(&mut copy, copying).map_err(|e| match refused(e) {
        // SQLite says that it was interrupted.
        _ if copying.stopped.load(Relaxed) => Error::Cancelled,
        other => other,
    })?;
    copy.close().map_err(|(_, e)| refused(e))?;
    let bytes = new.finish(Some(file.path()))?;
    Ok(Copied {
        holds,
        bytes,
        damage,
        ..Copied::default()
    })
}

/// Reads the copy whole. It may come from somebody else, like any file.
fn check(
    copy: &mut Connection,
    copying: &Copying,
) -> rusqlite::Result<(Vec<String>, Option<String>)> {
    copy.set_db_config(DbConfig::SQLITE_DBCONFIG_DEFENSIVE, true)?;
    copy.set_db_config(DbConfig::SQLITE_DBCONFIG_TRUSTED_SCHEMA, false)?;
    let stopped = copying.stopped.clone();
    let stop = move || stopped.load(Relaxed);
    copy.progress_handler(1000, Some(stop))?;
    let mut statement = copy.prepare("PRAGMA quick_check(3)")?;
    let found = statement.query_map([], |row| row.get::<_, String>(0))?;
    let found = found.collect::<rusqlite::Result<Vec<_>>>()?.join("\n");
    drop(statement);
    // Damage may keep the tables from being listed: the copy is worth having all the same.
    let damage = (found != "ok").then_some(found);
    let holds = match holds(copy) {
        Err(_) if damage.is_some() => vec![],
        holds => holds?,
    };
    Ok((holds, damage))
}

fn holds(connection: &Connection) -> rusqlite::Result<Vec<String>> {
    // Neither the tables of SQLite, nor those that a full-text index keeps for itself.
    let sql = "WITH
        t AS (SELECT type FROM pragma_table_list
              WHERE schema = 'main' AND substr(name, 1, 7) <> 'sqlite_'),
        s AS (SELECT type FROM sqlite_schema WHERE sql IS NOT NULL)
        SELECT (SELECT count(*) FROM t WHERE type IN ('table', 'virtual')),
               (SELECT count(*) FROM t WHERE type = 'view'),
               (SELECT count(*) FROM s WHERE type = 'index'),
               (SELECT count(*) FROM s WHERE type = 'trigger')";
    connection.query_row(sql, [], |row| {
        let count = |at| row.get::<_, i64>(at).map(i64::unsigned_abs);
        Ok(describe(&[
            (count(0)?, "table, with its rows", "tables, with their rows"),
            (count(1)?, "view", "views"),
            (count(2)?, "index", "indexes"),
            (count(3)?, "trigger", "triggers"),
        ]))
    })
}
