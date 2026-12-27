//! Backs up with `mysqldump` or `mariadb-dump`, the official tools: only they know all that a
//! database can hold. There is no restore: what they write is a script, which can change any
//! database of the server.

use std::{
    fs,
    io::{BufRead, BufReader},
    path::Path,
    process::Stdio,
};

use rowdeo_core::{
    Cell, Error, Result, Tls,
    backup::{Contents, Copied, Copying, NewFile, describe, error as unwritten},
    tool::{self, Tool},
    trusted_roots,
};
use tokio::sync::MutexGuard;

use crate::{Connector, client::Client};

/// What is different between the two products.
struct Flavor {
    name: &'static str,
    tool: &'static str,
    setting: &'static str,
    /// The client that reads the file.
    client: &'static str,
    /// The oldest one that was tried: those before may check the server less.
    since: u32,
    options: &'static [&'static str],
    encrypted: &'static [&'static str],
    plain: &'static [&'static str],
}

const MYSQL: Flavor = Flavor {
    name: "MySQL",
    tool: "mysqldump",
    setting: "rowdeo.mysql.toolsFolder",
    client: "mysql",
    since: 8,
    // Without the state of the replication, that is not of this database.
    options: &["--no-login-paths", "--set-gtid-purged=OFF"],
    encrypted: &["--ssl-mode=VERIFY_IDENTITY"],
    // Rowdeo asks for this key too, when nothing else hides the password.
    plain: &["--ssl-mode=DISABLED", "--get-server-public-key"],
};

const MARIADB: Flavor = Flavor {
    name: "MariaDB",
    tool: "mariadb-dump",
    setting: "rowdeo.mariadb.toolsFolder",
    client: "mariadb",
    since: 11,
    options: &[],
    // Without a list of authorities, it accepts any server that knows the password.
    encrypted: &["--ssl", "--ssl-verify-server-cert"],
    plain: &["--skip-ssl"],
};

/// The rights without which a part is missing from the file, and nothing says so, each with those
/// that show the same.
const RIGHTS: [(&str, &[&str]); 5] = [
    ("SELECT", &[]),
    ("SHOW VIEW", &[]),
    ("TRIGGER", &[]),
    ("EVENT", &[]),
    (
        "EXECUTE",
        &[
            "SHOW_ROUTINE",
            "SHOW CREATE ROUTINE",
            "ALTER ROUTINE",
            "CREATE ROUTINE",
        ],
    ),
];

/// Engines whose tables show the rows of others: the tools leave them out.
const ELSEWHERE: &str = "'MRG_MYISAM', 'FEDERATED', 'CONNECT', 'SPIDER', 'OQGRAPH'";

/// What both the server and the file can count.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Parts {
    tables: u64,
    views: u64,
    sequences: u64,
    triggers: u64,
    routines: u64,
    events: u64,
}

impl Parts {
    /// `without_rows` of the tables have none in the file.
    fn describe(self, without_rows: u64) -> Vec<String> {
        describe(&[
            (
                self.tables.saturating_sub(without_rows),
                "table, with its rows",
                "tables, with their rows",
            ),
            (
                without_rows,
                "table without its rows",
                "tables without their rows",
            ),
            (self.views, "view", "views"),
            (self.sequences, "sequence", "sequences"),
            (self.triggers, "trigger", "triggers"),
            (
                self.routines,
                "function or procedure",
                "functions and procedures",
            ),
            (self.events, "scheduled event", "scheduled events"),
        ])
    }
}

/// What the server says of a database, to this account.
struct Found {
    parts: Parts,
    without_rows: u64,
    without_transactions: u64,
    versioned: u64,
    bytes: u64,
}

pub async fn contents(
    connector: &Connector,
    client: &mut Client,
    product: &str,
    database: &str,
    folder: Option<&Path>,
) -> Result<Contents> {
    let (flavor, server) = flavor(client, product).await?;
    let tool = dumper(flavor, server, folder).await?;
    connector.options()?;
    let found = look(client, database).await?;
    let Flavor {
        client: program, ..
    } = flavor;
    let mut leaves_out: Vec<_> = [
        "Users, roles and their rights",
        "The other databases of the server, its settings, and the state of the replication",
        "The name of the database, and its own character set and sort order: tables keep theirs",
        "Changes that are not committed yet",
    ]
    .map(String::from)
    .into();
    if found.without_rows > 0 {
        leaves_out.push("Rows that tables only show from other tables or servers".into());
    }
    if found.versioned > 0 {
        leaves_out.push("The past rows of tables that keep their history".into());
    }
    let mut notes = vec![
        "Nothing is locked: others can read and write meanwhile. The backup has the rows as they were at the start.".to_owned(),
    ];
    if found.without_transactions > 0 {
        let (one, many) = ("table has no transactions", "tables have no transactions");
        let count = describe(&[(found.without_transactions, one, many)]).concat();
        notes.push(format!(
            "{count} (MyISAM and others). Changes made there meanwhile may be in the backup, or only half of them: back up when nobody writes."
        ));
    }
    notes.extend([
        "Nobody should create, alter, empty or remove a table meanwhile: the backup could fail, or miss rows.".into(),
        format!("Rowdeo does not restore this file. It is a script, which can change any database of the server. The official client, {program}, runs it."),
    ]);
    Ok(Contents {
        holds: found.parts.describe(found.without_rows),
        leaves_out,
        bytes: found.bytes,
        tool: Some(tool.named(flavor.tool)),
        warning: holes(client, database).await?,
        notes,
        extension: Some("sql"),
        ..Contents::default()
    })
}

/// `client` is only held for a moment: the tree can still be browsed meanwhile.
pub async fn dump(
    connector: &Connector,
    mut client: MutexGuard<'_, Client>,
    product: &str,
    database: &str,
    folder: Option<&Path>,
    to: &Path,
    copying: &Copying,
) -> Result<Copied> {
    let new = NewFile::create(to, &[])?;
    let (flavor, server) = flavor(&mut client, product).await?;
    let tool = dumper(flavor, server, folder).await?;
    let found = look(&mut client, database).await?;
    drop(client);
    let home = tool::home()?;
    let mut command = tool::command(&tool, home.path());
    // Instead of all the settings of the user. It must come first.
    command.arg("--defaults-file=/dev/stdin");
    command.args(flavor.options).args([
        "--single-transaction",
        "--routines",
        "--events",
        "--triggers",
        "--hex-blob",
        // They belong to the server, and need more rights.
        "--no-tablespaces",
        // Running the file must never remove a table that is there.
        "--skip-add-drop-table",
        "--default-character-set=utf8mb4",
        "--max-allowed-packet=1G",
        // By a socket, `localhost` could be another server.
        "--protocol=TCP",
    ]);
    match connector.config.tls {
        Tls::Verify => {
            let roots = home.path().join("roots.pem");
            fs::write(&roots, trusted_roots()?).map_err(unwritten)?;
            command.args(flavor.encrypted);
            command.arg(format!("--ssl-ca={}", roots.display()));
        }
        Tls::Disable => {
            command.args(flavor.plain);
        }
    }
    command
        .arg(format!("--host={}", connector.config.host))
        .arg(format!("--port={}", connector.config.port))
        .arg(format!("--user={}", connector.config.user))
        .args(["--", database])
        .stdout(Stdio::from(
            fs::File::create_new(new.path()).map_err(unwritten)?,
        ));
    let options = connector.options()?;
    let said = tool::run(command, options.as_bytes(), copying, Some(&new.path())).await;
    let said = said.map_err(|error| match error {
        Error::Unsupported(said) => Error::Unsupported(format!("{} failed\n{said}", flavor.tool)),
        other => other,
    })?;

    copying.reached(1, 1)?;
    let written = new.path();
    let stopped = copying.stopped.clone();
    let reading = tokio::task::spawn_blocking(move || {
        let file = fs::File::open(written).map_err(unread)?;
        read(BufReader::with_capacity(1 << 16, file), || {
            stopped.load(std::sync::atomic::Ordering::Relaxed)
        })
    });
    let parts = reading
        .await
        .map_err(|_| Error::Unsupported("The backup could not be read again.".into()))??;
    if parts != found.parts {
        let list = |parts: Parts| match parts.describe(0) {
            parts if parts.is_empty() => "nothing".to_owned(),
            parts => parts.join(", "),
        };
        return Err(Error::Unsupported(format!(
            "The file does not hold what the server announced\nThe server: {}.\nThe file: {}.\nIf somebody was changing the tables, try again.",
            list(found.parts),
            list(parts)
        )));
    }
    let bytes = new.finish(None)?;
    Ok(Copied {
        holds: parts.describe(found.without_rows),
        bytes,
        notes: (!said.is_empty()).then_some(said),
        ..Copied::default()
    })
}

/// From what the server says of itself: the user may have chosen the wrong product, and each has
/// its own tool.
async fn flavor(client: &mut Client, product: &str) -> Result<(&'static Flavor, u32)> {
    let (rows, _) = client.run("SELECT VERSION()", &[]).await?;
    let version = rows.into_iter().flatten().flatten().next();
    let version = version.unwrap_or_default();
    let (flavor, right) = match product {
        "mariadb" => (&MARIADB, version.contains("MariaDB")),
        _ => (
            &MYSQL,
            !["MariaDB", "TiDB"]
                .iter()
                .any(|other| version.contains(other)),
        ),
    };
    if !right {
        return Err(Error::Unsupported(format!(
            "This server is not {}\nIt says that it is {version}. Rowdeo only backs up MySQL and MariaDB, each with its own tool: choose the right type in the connection.",
            flavor.name
        )));
    }
    let major = version.split('.').next().and_then(|text| text.parse().ok());
    Ok((flavor, major.unwrap_or_default()))
}

/// The oldest that knows this server.
async fn dumper(flavor: &Flavor, server: u32, folder: Option<&Path>) -> Result<Tool> {
    let Flavor { name, tool, .. } = flavor;
    // A mistake in the settings of the user would even keep it from saying its version.
    let found = tool::find(tool, &["--no-defaults", "--version"], folder).await?;
    // MariaDB also installs its own under the name of the other.
    let mut found = found
        .into_iter()
        .filter(|tool| tool.about.contains("MariaDB") == (*name == "MariaDB"))
        .collect::<Vec<_>>();
    let least = server.max(flavor.since);
    match found.iter().position(|tool| tool.major >= least) {
        Some(at) => Ok(found.swap_remove(at)),
        None => Err(match found.last() {
            Some(newest) => Error::Unsupported(format!(
                "{tool} is too old\nThe newest one found is {}, and this server needs {least} or newer. Install the tools of {name} {least}.{}",
                newest.version,
                tool::elsewhere(flavor.setting)
            )),
            None => tool::missing(tool, folder, name, flavor.setting),
        }),
    }
}

async fn look(client: &mut Client, database: &str) -> Result<Found> {
    let name = || Some(database.to_owned());
    let sql = "SELECT COUNT(*) FROM information_schema.SCHEMATA WHERE SCHEMA_NAME = ?";
    if numbers(client, sql, &[name()]).await? != [1] {
        return Err(Error::Unsupported(format!(
            "There is no database {database} on this server, or this account may not see it."
        )));
    }
    let sql = format!(
        "SELECT COALESCE(SUM(TABLE_TYPE IN ('BASE TABLE', 'SYSTEM VERSIONED')), 0),
            COALESCE(SUM(TABLE_TYPE = 'VIEW'), 0),
            COALESCE(SUM(TABLE_TYPE = 'SEQUENCE'), 0),
            COALESCE(SUM(UPPER(t.ENGINE) IN ({ELSEWHERE})), 0),
            COALESCE(SUM(TABLE_TYPE IN ('BASE TABLE', 'SYSTEM VERSIONED')
                AND COALESCE(e.TRANSACTIONS, 'NO') <> 'YES'
                AND UPPER(t.ENGINE) NOT IN ({ELSEWHERE})), 0),
            COALESCE(SUM(TABLE_TYPE = 'SYSTEM VERSIONED'), 0),
            COALESCE(SUM(DATA_LENGTH), 0)
        FROM information_schema.TABLES t
        LEFT JOIN information_schema.ENGINES e ON e.ENGINE = t.ENGINE
        WHERE TABLE_SCHEMA = ?"
    );
    let tables = numbers(client, &sql, &[name()]).await?;
    let sql = "SELECT
        (SELECT COUNT(*) FROM information_schema.TRIGGERS WHERE TRIGGER_SCHEMA = ?),
        (SELECT COUNT(*) FROM information_schema.ROUTINES WHERE ROUTINE_SCHEMA = ?),
        (SELECT COUNT(*) FROM information_schema.EVENTS WHERE EVENT_SCHEMA = ?)";
    let others = numbers(client, sql, &[name(), name(), name()]).await?;
    let (
        &[
            tables,
            views,
            sequences,
            without_rows,
            without_transactions,
            versioned,
            bytes,
        ],
        &[triggers, routines, events],
    ) = (&tables[..], &others[..])
    else {
        return Err(crate::client::unexpected());
    };
    Ok(Found {
        parts: Parts {
            tables,
            views,
            sequences,
            triggers,
            routines,
            events,
        },
        without_rows,
        without_transactions,
        versioned,
        bytes,
    })
}

/// The only row of a query that counts.
async fn numbers(client: &mut Client, sql: &str, values: &[Cell]) -> Result<Vec<u64>> {
    let (rows, _) = client.run(sql, values).await?;
    let row = rows.into_iter().next().unwrap_or_default();
    let read = |cell: Cell| cell?.parse().ok();
    Ok(row.into_iter().filter_map(read).collect())
}

/// The server hides from an account what it has no right to, and the tools then leave it out
/// without a word.
async fn holes(client: &mut Client, database: &str) -> Result<Option<String>> {
    let (rows, _) = client.run("SELECT CURRENT_USER()", &[]).await?;
    let user = rows.into_iter().flatten().flatten().next();
    let user = user.unwrap_or_default();
    let (name, host) = user.rsplit_once('@').unwrap_or((&user, "%"));
    let grantee = Some(format!("'{name}'@'{host}'"));
    let mut sql = "SELECT PRIVILEGE_TYPE FROM information_schema.SCHEMA_PRIVILEGES
        WHERE GRANTEE = ? AND ? LIKE TABLE_SCHEMA"
        .to_owned();
    let mut values = vec![grantee.clone(), Some(database.to_owned())];
    // With this one, a right on everything may not be one on this database.
    let partial = "SHOW VARIABLES LIKE 'partial_revokes'";
    let (rows, _) = client.run(partial, &[]).await?;
    if rows.iter().all(|row| row[1].as_deref() != Some("ON")) {
        sql.push_str(
            " UNION SELECT PRIVILEGE_TYPE FROM information_schema.USER_PRIVILEGES
                WHERE GRANTEE = ?",
        );
        values.push(grantee);
    }
    let (rows, _) = client.run(&sql, &values).await?;
    let has: Vec<_> = rows.into_iter().flatten().flatten().collect();
    Ok(warning(&user, &has))
}

fn warning(user: &str, has: &[String]) -> Option<String> {
    let has = |right: &str| has.iter().any(|one| one == right);
    let missing: Vec<_> = RIGHTS
        .iter()
        .filter(|(right, same)| !has(right) && !same.iter().any(|right| has(right)))
        .map(|(right, _)| *right)
        .collect();
    (!missing.is_empty()).then(|| {
        format!(
            "Parts of the database may be missing from this backup\nRowdeo does not find these rights of {user} on the whole database: {}. The server hides what an account may not see, and nothing tells that it is there. An account with all these rights makes a backup without holes.",
            missing.join(", ")
        )
    })
}

/// What the file holds, read down to its last line, which says that it is complete.
fn read(mut file: impl BufRead, is_stopped: impl Fn() -> bool) -> Result<Parts> {
    /// Enough to know what a line is. Those with rows can be very long.
    const START: usize = 1024;
    let mut parts = Parts::default();
    // Between two marks, a body has lines of its own that are not to be counted.
    let (mut in_body, mut counted) = (false, false);
    let mut complete = false;
    let mut line = vec![];
    loop {
        let part = file.fill_buf().map_err(unread)?;
        if is_stopped() {
            return Err(Error::Cancelled);
        }
        let end = part.iter().position(|byte| *byte == b'\n');
        let (length, at_end) = (end.unwrap_or(part.len()), part.is_empty());
        let room = START.saturating_sub(line.len());
        line.extend_from_slice(&part[..length.min(room)]);
        file.consume(length + usize::from(end.is_some()));
        if end.is_none() && !at_end {
            continue;
        }
        let text = String::from_utf8_lossy(&line);
        let text = text.trim_end();
        if text.starts_with("DELIMITER ") {
            (in_body, counted) = (text != "DELIMITER ;", false);
        } else if in_body && !counted {
            if let Some(count) = body(text, &mut parts) {
                *count += 1;
                counted = true;
            }
        } else if !in_body {
            let count = match text {
                _ if text.starts_with("CREATE TABLE ") => Some(&mut parts.tables),
                _ if text.starts_with("CREATE SEQUENCE ") => Some(&mut parts.sequences),
                _ if text.starts_with("/*!50001 VIEW ") => Some(&mut parts.views),
                _ => None,
            };
            if let Some(count) = count {
                *count += 1;
            }
        }
        if !text.is_empty() {
            complete = text.starts_with("-- Dump completed");
        }
        line.clear();
        if at_end {
            break;
        }
    }
    match complete {
        true => Ok(parts),
        false => Err(Error::Unsupported(
            "The backup is not complete: its last line is missing.".into(),
        )),
    }
}

/// What the first line of a body creates: `/*!50003 CREATE*/ ... TRIGGER`, or `CREATE ... FUNCTION`.
/// Names in quotes are skipped: they can be any word.
fn body<'a>(line: &str, parts: &'a mut Parts) -> Option<&'a mut u64> {
    if !line.starts_with("CREATE ") && !(line.starts_with("/*!") && line.contains(" CREATE*/")) {
        return None;
    }
    let mut words = line.split('`').step_by(2).flat_map(str::split_whitespace);
    let kind = words.find_map(|word| {
        let word = word.to_ascii_uppercase();
        ["TRIGGER", "EVENT", "FUNCTION", "PROCEDURE", "PACKAGE"]
            .into_iter()
            .find(|kind| *kind == word)
    });
    match kind? {
        "TRIGGER" => Some(&mut parts.triggers),
        "EVENT" => Some(&mut parts.events),
        _ => Some(&mut parts.routines),
    }
}

fn unread(error: std::io::Error) -> Error {
    Error::Unsupported(format!("The backup could not be read again: {error}"))
}

impl Connector {
    /// What the tool reads as its options file, by its standard input: only the password.
    fn options(&self) -> Result<String> {
        let password = self.config.password.expose();
        if password.contains(['\r', '\n', '\0']) {
            return Err(Error::Unsupported(
                "The password of this connection has a line break, which cannot be given to the tool.".into(),
            ));
        }
        let password = password.replace('\\', "\\\\").replace('"', "\\\"");
        Ok(format!("[client]\npassword=\"{password}\"\n"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FILE: &str = "-- MySQL dump
CREATE TABLE `a` (
INSERT INTO `a` VALUES (1,'x\\nCREATE TABLE `no`');
/*!50001 CREATE VIEW `v` AS SELECT
/*!50003 SET sql_mode = '' */ ;
DELIMITER ;;
/*!50003 CREATE*/ /*!50017 DEFINER=`my EVENT `@`%`*/ /*!50003 trigger tr BEFORE INSERT ON a FOR EACH ROW BEGIN
CREATE TABLE `no` (a int); END */;;
DELIMITER ;
DELIMITER ;;
/*!50003 SET time_zone = 'SYSTEM' */ ;;
/*!50106 CREATE*/ /*!50117 DEFINER=`a`@`%`*/ /*!50106 EVENT `e` ON SCHEDULE EVERY 1 DAY DO SELECT 1 */ ;;
DELIMITER ;
DELIMITER ;;
CREATE DEFINER=`a`@`%` PROCEDURE `p`()
CREATE FUNCTION no() ;;
DELIMITER ;
/*!50001 VIEW `v` AS select 1 */;

-- Dump completed on 2026-12-27 14:59:39
";

    #[test]
    fn counts_what_a_file_holds() {
        let parts = Parts {
            tables: 1,
            views: 1,
            sequences: 0,
            triggers: 1,
            routines: 1,
            events: 1,
        };
        // Cut anywhere: a line may come in several parts.
        for size in [1, 7, 4096] {
            let file = BufReader::with_capacity(size, FILE.as_bytes());
            assert_eq!(read(file, || false).unwrap(), parts);
        }
        let half = &FILE.as_bytes()[..FILE.len() - 60];
        let refused = read(half, || false).unwrap_err().to_string();
        assert!(refused.contains("not complete"), "{refused}");
        assert!(read(&b""[..], || false).is_err());
        assert!(matches!(
            read(FILE.as_bytes(), || true),
            Err(Error::Cancelled)
        ));
    }

    #[test]
    fn says_which_rights_are_missing() {
        let has = |rights: &[&str]| {
            let rights: Vec<_> = rights.iter().map(ToString::to_string).collect();
            warning("ada@%", &rights)
        };
        assert_eq!(
            has(&["SELECT", "SHOW VIEW", "TRIGGER", "EVENT", "SHOW_ROUTINE"]),
            None
        );
        let missing = has(&["SELECT", "SHOW VIEW", "EVENT"]).unwrap();
        assert!(
            missing.contains("whole database: TRIGGER, EXECUTE."),
            "{missing}"
        );
    }
}
