//! Backs up with `pg_dump` and restores with `pg_restore`, the official tools: only they know all
//! that a database can hold. Only the custom format is read: a script could hold commands of
//! `psql`, which run programs on this machine.

use std::{
    fs,
    path::{Path, PathBuf},
    process::Stdio,
};

use rowdeo_core::{
    Error, Result,
    backup::{Contents, Copied, Copying, NewFile, describe, error as unwritten},
    tool::{self, Tool},
    trusted_roots,
};
use tempfile::TempDir;
use tokio_postgres::{
    Client,
    config::{Host, SslMode},
};

use crate::{Connector, error, quote};

/// Longer names are cut by the server: the database would have another one.
const NAME_BYTES: usize = 63;

/// What the server cannot give, or what would put a password in the file.
const LEFT_OUT: &[&str] = &[
    "Users, roles and their passwords",
    "The other databases of the server, and its settings",
    "The files of extensions: the server that restores needs them too",
    "Rows of foreign tables, which are on other servers",
    "Subscriptions to other servers, since they can hold passwords",
    "Changes that are not committed yet",
];

/// Without the parts of the system, nor those that extensions bring along.
const HOLDS: &str = "WITH spaces AS (
        SELECT oid FROM pg_catalog.pg_namespace
        WHERE nspname !~ '^(pg_|information_schema$)'
    ), brought AS (
        SELECT classid, objid FROM pg_catalog.pg_depend WHERE deptype = 'e'
    ), relations AS (
        SELECT relkind FROM pg_catalog.pg_class WHERE relnamespace IN (SELECT oid FROM spaces)
            AND ('pg_catalog.pg_class'::regclass, oid) NOT IN (SELECT classid, objid FROM brought)
    )
    SELECT (SELECT count(*) FROM relations WHERE relkind IN ('r', 'p')),
        (SELECT count(*) FROM relations WHERE relkind = 'v'),
        (SELECT count(*) FROM relations WHERE relkind = 'm'),
        (SELECT count(*) FROM relations WHERE relkind = 'f'),
        (SELECT count(*) FROM relations WHERE relkind = 'S'),
        (SELECT count(*) FROM pg_catalog.pg_proc WHERE pronamespace IN (SELECT oid FROM spaces)
            AND ('pg_catalog.pg_proc'::regclass, oid) NOT IN (SELECT classid, objid FROM brought)),
        (SELECT count(*) FROM pg_catalog.pg_trigger WHERE NOT tgisinternal),
        (SELECT count(*) FROM pg_catalog.pg_extension WHERE extname <> 'plpgsql'),
        (SELECT count(*) FROM pg_catalog.pg_largeobject_metadata),
        (SELECT count(*) FROM pg_catalog.pg_user_mappings)";

const PARTS: [(&str, &str); 10] = [
    ("table, with its rows", "tables, with their rows"),
    ("view", "views"),
    ("materialized view", "materialized views"),
    (
        "foreign table, without its rows",
        "foreign tables, without their rows",
    ),
    ("sequence", "sequences"),
    ("function or procedure", "functions and procedures"),
    ("trigger", "triggers"),
    ("extension, by its name", "extensions, by their names"),
    ("large object", "large objects"),
    (
        "account on another server, with its password if it has one",
        "accounts on other servers, with their passwords if they have some",
    ),
];

/// The account can make the server run programs, or read and write its files. The roles do not
/// exist before PostgreSQL 11.
const POWERFUL: &str = "SELECT current_user::text, bool_or(rolname = current_user AND rolsuper
        OR rolname IN ('pg_execute_server_program', 'pg_write_server_files')
            AND pg_catalog.pg_has_role(oid, 'USAGE'))
    FROM pg_catalog.pg_roles";

/// `folder` is where the user says that the tools are.
pub async fn contents(
    connector: &Connector,
    client: &Client,
    folder: Option<&Path>,
) -> Result<Contents> {
    let row = client
        .query_one(
            "SELECT pg_catalog.pg_database_size(current_database()),
                current_setting('server_version_num')::int / 10000",
            &[],
        )
        .await
        .map_err(error)?;
    let bytes: i64 = row.try_get(0).map_err(error)?;
    let tool = dumper(folder, row.try_get(1).map_err(error)?).await?;
    connector.checks_password()?;
    Ok(Contents {
        holds: holds(client).await?,
        leaves_out: LEFT_OUT.iter().map(ToString::to_string).collect(),
        bytes: bytes.unsigned_abs(),
        tool: Some(named("pg_dump", &tool)),
        ..Contents::default()
    })
}

pub async fn dump(
    connector: &Connector,
    client: &Client,
    database: &str,
    folder: Option<&Path>,
    to: &Path,
    copying: &Copying,
) -> Result<Copied> {
    let new = NewFile::create(to, &[])?;
    let row = client
        .query_one(
            "SELECT current_setting('server_version_num')::int / 10000",
            &[],
        )
        .await
        .map_err(error)?;
    let tool = dumper(folder, row.try_get(0).map_err(error)?).await?;
    let home = home()?;
    let mut command = tool::command(&tool, home.path());
    command.args(["--format=custom", "--no-subscriptions", "--password"]);
    command.arg(format!(
        "--dbname={}",
        connector.address(database, home.path())?
    ));
    // The tool gets the file itself, and not a pipe: it can then write where each table is.
    command.stdout(fs::File::create_new(new.path()).map_err(unwritten)?);
    let password = connector.checks_password()?;
    let said = tool::run(command, password, copying, Some(&new.path())).await;
    let said = said.map_err(|e| explained("pg_dump", e))?;

    // Reads it whole, down to the last row, and only then says what is in it.
    copying.reached(1, 1)?;
    let reader = restorer(folder).await?;
    let mut command = tool::command(&reader, home.path());
    command
        .arg("--file=/dev/null")
        .arg(new.path())
        .stdout(Stdio::null());
    let read = tool::run(command, b"", copying, None).await;
    read.map_err(|e| explained("pg_restore", e))?;
    let entries = list(&reader, home.path(), &new.path(), copying).await?;
    let bytes = new.finish(None)?;
    Ok(Copied {
        holds: summary(&entries),
        bytes,
        notes: noted(&said),
        ..Copied::default()
    })
}

/// What a backup holds, and what restoring it could do.
pub async fn archive(
    connector: &Connector,
    client: &Client,
    folder: Option<&Path>,
    file: &Path,
) -> Result<Contents> {
    connector.writes()?;
    let tool = restorer(folder).await?;
    let entries = list(&tool, home()?.path(), file, &Copying::default()).await?;
    let row = client.query_one(POWERFUL, &[]).await.map_err(error)?;
    let user: String = row.try_get(0).map_err(error)?;
    let powerful: bool = row.try_get(1).map_err(error)?;
    let warning = match powerful {
        true => format!(
            "This file can run programs on the server\nThe account {user} has the right to, and restoring runs the SQL of the file with all its rights. It can also change the other databases. Only go on if you trust where the file comes from."
        ),
        false => format!(
            "Restoring runs the SQL of this file\nIt has all the rights of the account {user}, on its other databases too. Only go on if you trust where the file comes from."
        ),
    };
    Ok(Contents {
        holds: summary(&entries),
        leaves_out: vec![
            format!("Owners and rights: everything will belong to {user}"),
            "The settings of the database, its encoding and its sort order: the new one has those of the server".into(),
            "Tablespaces, and subscriptions to other servers".into(),
        ],
        bytes: fs::metadata(file).map_err(unread)?.len(),
        tool: Some(named("pg_restore", &tool)),
        entries,
        warning: Some(warning),
    })
}

/// Into a database that this makes, and removes if anything goes wrong.
pub async fn restore(
    connector: &Connector,
    client: &Client,
    folder: Option<&Path>,
    file: &Path,
    name: &str,
    copying: &Copying,
) -> Result<Copied> {
    connector.writes()?;
    let password = connector.checks_password()?;
    if name.is_empty() || name.len() > NAME_BYTES || name.contains('\0') {
        return Err(Error::Unsupported(format!(
            "The name of a database has 1 to {NAME_BYTES} bytes."
        )));
    }
    let tool = restorer(folder).await?;
    let home = home()?;
    let mut command = tool::command(&tool, home.path());
    command.args([
        "--exit-on-error",
        "--no-owner",
        "--no-privileges",
        "--no-tablespaces",
        "--no-subscriptions",
        "--password",
    ]);
    command.arg(format!(
        "--dbname={}",
        connector.address(name, home.path())?
    ));
    command.arg(file).stdout(Stdio::null());
    if copying.is_stopped() {
        return Err(Error::Cancelled);
    }
    // Refused if there is one already. The usual template may hold objects of its own.
    let create = format!("CREATE DATABASE {} TEMPLATE template0", quote(name));
    client.batch_execute(&create).await.map_err(error)?;
    let made = "SELECT oid FROM pg_catalog.pg_database WHERE datname = $1";
    let id = match client.query_one(made, &[&name]).await {
        Ok(row) => row.try_get(0),
        Err(lost) => Err(lost),
    };
    // Only when the connection is lost right there.
    let id: u32 = id.map_err(|e| error(e).and("The new database is there, and empty."))?;

    let restored = async {
        let said = tool::run(command, password, copying, None).await;
        let said = said.map_err(|e| explained("pg_restore", e))?;
        let new = connector.connect(Some(name)).await?;
        let size = "SELECT pg_catalog.pg_database_size(current_database())";
        let row = new.client.query_one(size, &[]).await.map_err(error)?;
        let bytes: i64 = row.try_get(0).map_err(error)?;
        Ok(Copied {
            holds: holds(&new.client).await?,
            bytes: bytes.unsigned_abs(),
            notes: noted(&said),
            ..Copied::default()
        })
    };
    let failed = match restored.await {
        Ok(copied) => return Ok(copied),
        Err(failed) => failed,
    };
    match remove(connector, id).await {
        Ok(()) => Err(failed),
        Err(kept) => Err(Error::Unsupported(format!(
            "{failed}\nThe new database {name} could not be removed, and is not complete: {kept}"
        ))),
    }
}

/// By its number: the SQL of the file may have given its name to another one.
async fn remove(connector: &Connector, id: u32) -> Result<()> {
    // The first connection may be the one that was lost.
    let connection = connector.connect(None).await?;
    let client = &connection.client;
    let named = "SELECT datname::text, current_setting('server_version_num')::int
        FROM pg_catalog.pg_database WHERE oid = $1";
    let Some(row) = client.query_opt(named, &[&id]).await.map_err(error)? else {
        return Ok(());
    };
    let name = quote(row.try_get(0).map_err(error)?);
    // The server may still be running the last statement of the tool.
    let force = if row.try_get::<_, i32>(1).map_err(error)? >= 130_000 {
        " WITH (FORCE)"
    } else {
        let end = "SELECT pg_catalog.pg_terminate_backend(pid)
            FROM pg_catalog.pg_stat_activity WHERE datid = $1";
        client.query(end, &[&id]).await.map_err(error)?;
        ""
    };
    let drop = format!("DROP DATABASE {name}{force}");
    client.batch_execute(&drop).await.map_err(error)
}

async fn holds(client: &Client) -> Result<Vec<String>> {
    let row = client.query_one(HOLDS, &[]).await.map_err(error)?;
    let mut parts = vec![];
    for (at, (one, many)) in PARTS.into_iter().enumerate() {
        let count: i64 = row.try_get(at).map_err(error)?;
        parts.push((count.unsigned_abs(), one, many));
    }
    Ok(describe(&parts))
}

/// The oldest that knows this server: `pg_dump` refuses one that is newer than itself.
async fn dumper(folder: Option<&Path>, server: i32) -> Result<Tool> {
    let server = server.unsigned_abs();
    let found = tool::find("pg_dump", folder).await?;
    let newest = found.last().map(|tool| tool.version.clone());
    found
        .into_iter()
        .find(|tool| tool.major >= server)
        .ok_or_else(|| match newest {
            Some(newest) => Error::Unsupported(format!(
                "pg_dump is too old for this server\nThe server is PostgreSQL {server}, and the newest pg_dump found is {newest}. Install the tools of PostgreSQL {server} or newer.{WHERE}"
            )),
            None => missing("pg_dump", folder),
        })
}

/// The newest one: it reads the files of all those before it.
async fn restorer(folder: Option<&Path>) -> Result<Tool> {
    let found = tool::find("pg_restore", folder).await?;
    found
        .into_iter()
        .last()
        .ok_or_else(|| missing("pg_restore", folder))
}

const WHERE: &str =
    " If they are in an unusual folder, write it in the setting “rowdeo.postgres.toolsFolder”.";

fn missing(name: &str, folder: Option<&Path>) -> Error {
    Error::Unsupported(match folder {
        Some(folder) => format!(
            "{name} was not found in {}\nThis folder comes from the setting “rowdeo.postgres.toolsFolder”. Correct it, or empty it to look in the usual places.",
            folder.display()
        ),
        None => format!(
            "{name} was not found\nRowdeo backs up and restores PostgreSQL with its official tools, which come with PostgreSQL or its client.{WHERE}"
        ),
    })
}

fn named(name: &str, tool: &Tool) -> String {
    format!("{name} {} ({})", tool.version, tool.path.display())
}

/// Private, and empty: the tools look there for the settings of the user.
fn home() -> Result<TempDir> {
    tempfile::Builder::new()
        .prefix("rowdeo-")
        .tempdir()
        .map_err(unwritten)
}

fn unread(error: std::io::Error) -> Error {
    Error::Unsupported(format!("The backup could not be read: {error}"))
}

/// Its table of contents, one part on each line. Runs nothing of the file.
async fn list(tool: &Tool, home: &Path, file: &Path, copying: &Copying) -> Result<Vec<String>> {
    let out: PathBuf = home.join("list");
    let mut command = tool::command(tool, home);
    command.arg("--list").arg(file);
    command.stdout(fs::File::create(&out).map_err(unwritten)?);
    let said = tool::run(command, b"", copying, None).await;
    said.map_err(|e| explained("pg_restore", e))?;
    let text = fs::read(&out).map_err(unread)?;
    Ok(entries(&String::from_utf8_lossy(&text)))
}

/// `215; 1259 16385 TABLE public users alice` is `TABLE public users alice`.
fn entries(list: &str) -> Vec<String> {
    let lines = list.lines().filter(|line| !line.starts_with(';'));
    lines
        .filter_map(|line| Some(line.split_once("; ")?.1.splitn(3, ' ').nth(2)?.to_owned()))
        .collect()
}

fn summary(entries: &[String]) -> Vec<String> {
    let count = |starts: &[&str], not: &[&str]| {
        let is = |entry: &&String| {
            starts.iter().any(|start| entry.starts_with(start))
                && !not.iter().any(|other| entry.starts_with(other))
        };
        entries.iter().filter(is).count() as u64
    };
    let tables = count(&["TABLE "], &["TABLE DATA ", "TABLE ATTACH "]);
    let filled = count(&["TABLE DATA "], &[]);
    // Not the same when some are cut into partitions, or were left empty on purpose.
    let (all, some) = match tables == filled {
        true => (tables, 0),
        false => (0, tables),
    };
    describe(&[
        (all, "table, with its rows", "tables, with their rows"),
        (some, "table", "tables"),
        (
            filled - all,
            "table with its rows",
            "tables with their rows",
        ),
        (count(&["VIEW "], &[]), "view", "views"),
        (
            count(&["MATERIALIZED VIEW "], &["MATERIALIZED VIEW DATA "]),
            "materialized view",
            "materialized views",
        ),
        (
            count(&["FOREIGN TABLE "], &[]),
            "foreign table",
            "foreign tables",
        ),
        (
            count(&["SEQUENCE "], &["SEQUENCE SET ", "SEQUENCE OWNED BY "]),
            "sequence",
            "sequences",
        ),
        (
            count(&["FUNCTION ", "PROCEDURE ", "AGGREGATE "], &[]),
            "function or procedure",
            "functions and procedures",
        ),
        (count(&["TRIGGER "], &[]), "trigger", "triggers"),
        (count(&["EXTENSION "], &[]), "extension", "extensions"),
        (
            count(&["USER MAPPING "], &[]),
            "account on another server",
            "accounts on other servers",
        ),
    ])
}

/// The tool asks for the password there when it has no terminal.
fn without_prompt(said: &str) -> &str {
    said.trim_start_matches("Password:").trim()
}

/// What a tool that succeeded has to say.
fn noted(said: &str) -> Option<String> {
    let said = without_prompt(said);
    (!said.is_empty()).then(|| said.to_owned())
}

fn explained(name: &str, error: Error) -> Error {
    match error {
        Error::Unsupported(said) => {
            Error::Unsupported(format!("{name} failed\n{}", without_prompt(&said)))
        }
        other => other,
    }
}

impl Connector {
    fn writes(&self) -> Result<()> {
        match self.read_only {
            true => Err(Error::Unsupported(
                "Restoring writes on the server: this connection is read-only.".into(),
            )),
            false => Ok(()),
        }
    }

    /// The line that the tool reads. It would take what follows a line break for something else.
    fn checks_password(&self) -> Result<&[u8]> {
        let password = self.config.get_password().unwrap_or_default();
        match password.iter().any(|byte| b"\r\n\0".contains(byte)) {
            true => Err(Error::Unsupported(
                "The password of this connection has a line break, which the tools of PostgreSQL cannot read.".into(),
            )),
            false => Ok(password),
        }
    }

    /// Where the tool connects: the same server, checked as strictly, and no secret.
    fn address(&self, database: &str, home: &Path) -> Result<String> {
        let host = match self.config.get_hosts() {
            [Host::Tcp(host)] => host.clone(),
            #[cfg(unix)]
            [Host::Unix(folder)] => folder.display().to_string(),
            _ => String::new(),
        };
        // The tools would read a list there, and try each one.
        if host.is_empty() || host.contains(',') {
            return Err(Error::Unsupported(
                "The host of this connection cannot be given to the tools of PostgreSQL.".into(),
            ));
        }
        let port = self.config.get_ports().first().unwrap_or(&5432).to_string();
        let nowhere = home.join("none").display().to_string();
        let mut settings = vec![
            ("host", host),
            ("port", port),
            (
                "user",
                self.config.get_user().unwrap_or_default().to_owned(),
            ),
            ("dbname", database.to_owned()),
            ("application_name", "Rowdeo".to_owned()),
            ("connect_timeout", "15".to_owned()),
            ("gssencmode", "disable".to_owned()),
            ("passfile", nowhere.clone()),
            ("sslcert", nowhere.clone()),
            ("sslkey", nowhere),
        ];
        match self.config.get_ssl_mode() {
            SslMode::Disable => settings.push(("sslmode", "disable".to_owned())),
            _ => {
                let roots = home.join("roots.pem");
                fs::write(&roots, trusted_roots()?).map_err(unwritten)?;
                settings.push(("sslmode", "verify-full".to_owned()));
                settings.push(("sslrootcert", roots.display().to_string()));
            }
        }
        let written = settings.into_iter().map(|(name, value)| {
            let value = value.replace('\\', "\\\\").replace('\'', "\\'");
            format!("{name}='{value}'")
        });
        Ok(written.collect::<Vec<_>>().join(" "))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_list_of_an_archive() {
        let list = ";
; Archive created at 2026-12-27 11:57:09 UTC
;     Dumped by pg_dump version: 18.7
215; 1259 16385 TABLE public two words alice
216; 1259 16390 VIEW public v alice
3400; 0 16385 TABLE DATA public two words alice
3; 3079 16400 EXTENSION - citext 
3410; 0 0 SEQUENCE SET public s alice
";
        let entries = entries(list);
        assert_eq!(entries[0], "TABLE public two words alice");
        assert_eq!(entries.len(), 5);
        assert_eq!(
            summary(&entries),
            ["1 table, with its rows", "1 view", "1 extension"]
        );
    }

    #[test]
    fn keeps_the_words_of_the_tool() {
        assert_eq!(noted("Password: "), None);
        assert_eq!(
            noted("Password: \nwarning: x").as_deref(),
            Some("warning: x")
        );
        let failed = explained("pg_dump", Error::Unsupported("Password: \nno".into()));
        assert_eq!(failed.to_string(), "pg_dump failed\nno");
    }
}
