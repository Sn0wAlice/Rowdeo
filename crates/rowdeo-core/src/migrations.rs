//! What Flyway, Prisma and Rails say of their migrations: the table where each keeps what it ran,
//! next to the files of the project. Nothing here runs, repairs or writes: these tables are read
//! like any other, and the rules are those of each tool with its usual settings.

use std::{
    cmp::Ordering,
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
};

use aws_lc_rs::digest::{SHA256, digest};
use serde::Serialize;

use crate::{ALL_ROWS, Cell, Error, NodeKind, Result, Session, TableQuery};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Tool {
    Flyway,
    Prisma,
    Rails,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum State {
    Applied,
    /// It ran, but nothing can say whether its file changed: it is not SQL, or has placeholders.
    Unchecked,
    Pending,
    /// A repeatable one, whose file changed since.
    Again,
    Failed,
    /// It started, and neither its end nor an error was written.
    Unfinished,
    /// Its file changed after it ran.
    Changed,
    /// It ran, and has no file.
    Missing,
    /// It never ran, and a later one did: the tool leaves it out.
    Skipped,
    /// Its version is not above the baseline: the tool takes it as done.
    Covered,
    RolledBack,
    Undone,
    /// The tool was told to forget it.
    Deleted,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Migration {
    pub state: State,
    pub version: Option<String>,
    pub name: String,
    /// The whole path of its file.
    pub file: Option<PathBuf>,
    /// As the server writes it.
    pub at: Option<String>,
    /// What the tool kept of the error.
    pub log: Option<String>,
}

/// What one tool did in one place.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct History {
    pub tool: Tool,
    pub table: String,
    /// How many files it was compared with. `None` without a folder.
    pub files: Option<usize>,
    pub migrations: Vec<Migration>,
    /// Why its rows or its files could not be read.
    pub error: Option<String>,
}

/// The tables of migrations in the node at `path`, compared with the files of `folders`: those of
/// each table, by its name.
pub async fn read(
    session: &dyn Session,
    path: &[String],
    mut folders: HashMap<String, Vec<PathBuf>>,
) -> Result<Vec<History>> {
    let mut histories = vec![];
    for node in session.introspect(path).await? {
        if node.kind != NodeKind::Table || !may_hold(&node.name) {
            continue;
        }
        let table: Vec<_> = path.iter().cloned().chain([node.name.clone()]).collect();
        let columns = session.introspect(&table).await?.into_iter();
        let columns = columns.filter(|node| node.kind == NodeKind::Column);
        let columns: Vec<_> = columns.map(|node| node.name.to_lowercase()).collect();
        let Some(tool) = tool_of(&node.name, &columns) else {
            continue;
        };
        let folders = folders.remove(&node.name).unwrap_or_default();
        let mut history = History {
            tool,
            table: node.name,
            files: None,
            migrations: vec![],
            error: None,
        };
        match compared(session, tool, table, folders).await {
            Ok((files, migrations)) => {
                (history.files, history.migrations) = (files, migrations);
            }
            Err(error) => history.error = Some(error.to_string()),
        }
        histories.push(history);
    }
    Ok(histories)
}

/// Its name is a setting of each tool. The columns then tell.
// ponytail: reading the columns of every table would find any name, one request for each.
fn may_hold(table: &str) -> bool {
    let table = table.to_lowercase();
    ["flyway", "migration", "schema_history", "schema_version"]
        .iter()
        .any(|part| table.contains(part))
}

fn tool_of(table: &str, columns: &[String]) -> Option<Tool> {
    let has = |wanted: &[&str]| wanted.iter().all(|name| columns.iter().any(|c| c == name));
    if has(&["installed_rank", "version", "type", "checksum", "success"]) {
        Some(Tool::Flyway)
    } else if has(&["migration_name", "started_at", "finished_at", "logs"]) {
        Some(Tool::Prisma)
    } else {
        // Other tools have a table of this name, with more columns.
        let is_rails = columns == ["version"] && table.to_lowercase().contains("schema_migrations");
        is_rails.then_some(Tool::Rails)
    }
}

async fn compared(
    session: &dyn Session,
    tool: Tool,
    table: Vec<String>,
    folders: Vec<PathBuf>,
) -> Result<(Option<usize>, Vec<Migration>)> {
    let rows = rows(session, table).await?;
    let files = if folders.is_empty() {
        None
    } else {
        let read = tokio::task::spawn_blocking(move || files(tool, &folders)).await;
        Some(
            read.unwrap_or_else(|_| Err(Error::Unsupported("The files could not be read".into())))?,
        )
    };
    let count = files.as_ref().map(Vec::len);
    // A folder without any says nothing of what is missing: it is the wrong one.
    let files = files.filter(|files| !files.is_empty());
    let files = files.as_deref();
    let migrations = match tool {
        Tool::Flyway => flyway(rows, files),
        Tool::Prisma => prisma(rows, files),
        Tool::Rails => rails(&rows, files),
    };
    Ok((count, migrations))
}

type Row = HashMap<String, String>;

async fn rows(session: &dyn Session, path: Vec<String>) -> Result<Vec<Row>> {
    let query = TableQuery {
        path,
        filter: String::new(),
        sort: None,
        limit: ALL_ROWS,
        offset: 0,
    };
    let (mut execution, statement) = session.open_table(&query).await?;
    let columns = execution.start(&statement).await?;
    let names: Vec<_> = columns.iter().map(|c| c.name.to_lowercase()).collect();
    let mut rows = vec![];
    loop {
        let batch = execution.next_batch(1000).await?;
        rows.extend(batch.rows.into_iter().map(|row| {
            let cells = names.iter().cloned().zip::<Vec<Cell>>(row);
            cells
                .filter_map(|(name, cell)| Some((name, cell?)))
                .collect()
        }));
        if batch.done {
            return Ok(rows);
        }
    }
}

/// A file of a migration.
#[derive(Debug, Clone, Default)]
struct File {
    path: PathBuf,
    /// Without its folder. For Prisma, the name of its folder.
    name: String,
    /// Empty for Rails, which does not compare it.
    text: String,
}

/// Far more than a project has: somebody chose the wrong folder.
const MOST_ENTRIES: usize = 50_000;

fn files(tool: Tool, folders: &[PathBuf]) -> Result<Vec<File>> {
    let failed = |path: &Path, error: std::io::Error| {
        Error::Unsupported(format!("{} could not be read: {error}", path.display()))
    };
    let mut found = vec![];
    let mut left = folders.to_vec();
    let mut entries = 0;
    while let Some(folder) = left.pop() {
        for entry in std::fs::read_dir(&folder).map_err(|error| failed(&folder, error))? {
            let entry = entry.map_err(|error| failed(&folder, error))?;
            entries += 1;
            if entries > MOST_ENTRIES {
                let message = "This folder holds too many files. Choose the one of the migrations.";
                return Err(Error::Unsupported(message.into()));
            }
            let (path, name) = (entry.path(), entry.file_name());
            let Some(name) = name.to_str() else { continue };
            // A link to a folder is not followed: it may lead back here.
            if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                left.push(path);
                continue;
            }
            let name = match tool {
                Tool::Flyway if flyway_name(name).is_some() => name,
                Tool::Prisma if name == "migration.sql" => {
                    let parent = folder.file_name().and_then(|name| name.to_str());
                    parent.unwrap_or_default()
                }
                Tool::Rails if rails_name(name).is_some() => name,
                _ => continue,
            };
            let text = if tool == Tool::Rails {
                String::new()
            } else {
                let bytes = std::fs::read(&path).map_err(|error| failed(&path, error))?;
                String::from_utf8_lossy(&bytes).into_owned()
            };
            found.push(File {
                name: name.to_owned(),
                path,
                text,
            });
        }
    }
    found.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(found)
}

/// `1.10` is after `1.9`, and `01` or `1.0` are the same as `1`.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Version(Vec<String>);

impl Version {
    fn parse(text: &str) -> Option<Self> {
        let text = text.replace('_', ".");
        let mut parts = vec![];
        for part in text.split('.') {
            if part.is_empty() || !part.bytes().all(|byte| byte.is_ascii_digit()) {
                return None;
            }
            parts.push(part.trim_start_matches('0').to_owned());
        }
        while parts.last().is_some_and(String::is_empty) {
            parts.pop();
        }
        Some(Self(parts))
    }
}

impl Ord for Version {
    fn cmp(&self, other: &Self) -> Ordering {
        // Too long for a number, so the longest is the greatest.
        let key = |version: &Self| -> Vec<(usize, String)> {
            let parts = version.0.iter();
            parts.map(|part| (part.len(), part.clone())).collect()
        };
        key(self).cmp(&key(other))
    }
}

impl PartialOrd for Version {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

/// The letter, the version as it is written, and the description: `V1_2__add_users.sql`.
fn flyway_name(file: &str) -> Option<(char, &str, String)> {
    let name = file.strip_suffix(".sql")?;
    let letter = name.chars().next().filter(|c| "VBR".contains(*c))?;
    let (version, description) = name[1..].split_once("__").unwrap_or((&name[1..], ""));
    let is_valid = match letter {
        'R' => version.is_empty(),
        _ => Version::parse(version).is_some(),
    };
    is_valid.then(|| (letter, version, description.replace('_', " ")))
}

/// Of the lines, without their ends nor the mark at the start: the same on every system.
fn flyway_checksum(text: &str) -> i32 {
    let mut hasher = crc32fast::Hasher::new();
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    for line in text.replace("\r\n", "\n").split(['\n', '\r']) {
        hasher.update(line.as_bytes());
    }
    hasher.finalize().cast_signed()
}

fn flyway(mut rows: Vec<Row>, files: Option<&[File]>) -> Vec<Migration> {
    let get = |row: &Row, name: &str| row.get(name).cloned().unwrap_or_default();
    let version = |row: &Row| row.get("version").and_then(|text| Version::parse(text));
    rows.sort_by_key(|row| get(row, "installed_rank").parse::<i64>().unwrap_or(0));
    // An undo or a repair is a row about another one.
    let mut fates: Vec<(Row, Option<State>)> = vec![];
    for row in rows {
        let kind = get(&row, "type");
        let fate = match &*kind {
            "DELETE" => State::Deleted,
            _ if kind.starts_with("UNDO_") => State::Undone,
            _ => {
                fates.push((row, None));
                continue;
            }
        };
        let is_same = |other: &Row| match version(&row) {
            Some(own) => version(other) == Some(own),
            None => {
                version(other).is_none() && get(other, "description") == get(&row, "description")
            }
        };
        let mut before = fates.iter_mut().rev();
        if let Some((_, state)) = before.find(|(other, state)| state.is_none() && is_same(other))
            && is_true(&get(&row, "success"))
        {
            *state = Some(fate);
        }
    }
    let alive = || fates.iter().filter(|(_, fate)| fate.is_none());
    let is_baseline = |row: &Row| get(row, "type").contains("BASELINE");
    let last = alive().filter_map(|(row, _)| version(row)).max();
    let baseline = alive().filter(|(row, _)| is_baseline(row));
    let baseline = baseline.filter_map(|(row, _)| version(row)).max();
    let latest: HashMap<_, _> = fates
        .iter()
        .enumerate()
        .filter(|(_, (row, fate))| fate.is_none() && version(row).is_none())
        .map(|(at, (row, _))| (get(row, "description"), at))
        .collect();

    let named = files.unwrap_or_default().iter();
    let named: Vec<_> = named
        .filter_map(|file| {
            let (letter, written, description) = flyway_name(&file.name)?;
            Some((file, letter, written, description))
        })
        .collect();
    let mut matched = HashSet::new();
    let mut found = vec![];
    for (at, (row, fate)) in fates.iter().enumerate() {
        let (own, description) = (version(row), get(row, "description"));
        let kind = get(row, "type");
        if own.is_none() && fate.is_none() && latest.get(&description) != Some(&at) {
            continue; // Superseded by its next run.
        }
        let letter = match own {
            Some(_) if is_baseline(row) => 'B',
            Some(_) => 'V',
            None => 'R',
        };
        let file = named.iter().find(|(_, other, written, text)| {
            *other == letter
                && match &own {
                    Some(own) => Version::parse(written).as_ref() == Some(own),
                    None => *text == description,
                }
        });
        let file = file.map(|(file, ..)| *file).filter(|_| fate.is_none());
        if let Some(file) = file {
            matched.insert(&file.path);
        }
        let state = match (fate, file) {
            (Some(fate), _) => *fate,
            _ if !is_true(&get(row, "success")) => State::Failed,
            _ if files.is_none() || matches!(&*kind, "BASELINE" | "SCHEMA") => State::Applied,
            (None, None) if !matches!(&*kind, "SQL" | "SQL_BASELINE") => State::Unchecked,
            (None, None) => State::Missing,
            (None, Some(file)) => match row.get("checksum") {
                None => State::Applied,
                Some(kept) if *kept == flyway_checksum(&file.text).to_string() => State::Applied,
                // Flyway puts the values in a repeatable one before it counts.
                Some(_) if own.is_none() && file.text.contains("${") => State::Unchecked,
                Some(_) if own.is_none() => State::Again,
                Some(_) => State::Changed,
            },
        };
        found.push(Migration {
            state,
            version: row.get("version").cloned(),
            name: description,
            file: file.map(|file| file.path.clone()),
            at: row.get("installed_on").cloned(),
            log: None,
        });
    }

    // Before anything ran, the last baseline file replaces those up to it. After, none is used.
    let first = named.iter().filter(|(_, letter, ..)| *letter == 'B');
    let first = first.filter_map(|(_, _, written, _)| Version::parse(written));
    let first = first.max().filter(|_| last.is_none());
    let edge = baseline.or_else(|| first.clone());
    let mut waiting: Vec<_> = named
        .into_iter()
        .filter(|(file, ..)| !matched.contains(&file.path))
        .map(|(file, letter, written, description)| {
            (Version::parse(written), letter, file, written, description)
        })
        .collect();
    // Repeatable ones come last.
    waiting.sort_by(|a, b| (a.0.is_none(), &a.0, &a.4).cmp(&(b.0.is_none(), &b.0, &b.4)));
    for (own, letter, file, written, name) in waiting {
        let state = match letter {
            'B' if own == first && first.is_some() => State::Pending,
            'B' => continue,
            'V' if edge.is_some() && own <= edge => State::Covered,
            'V' if own < last => State::Skipped,
            _ => State::Pending,
        };
        found.push(Migration {
            state,
            version: own.map(|_| written.replace('_', ".")),
            name,
            file: Some(file.path.clone()),
            at: None,
            log: None,
        });
    }
    found
}

/// As the server writes it.
fn is_true(text: &str) -> bool {
    matches!(text, "t" | "true" | "TRUE" | "1")
}

/// Git may have changed the ends of the lines, and old versions left out some zeros.
fn is_prisma_checksum(text: &str, kept: &str) -> bool {
    let unix = text.replace("\r\n", "\n");
    let windows = text.replace('\n', "\r\n");
    [text, &unix, &windows].iter().any(|text| {
        let hash = digest(&SHA256, text.as_bytes());
        let hex = |short: bool| -> String {
            let bytes = hash.as_ref().iter();
            bytes
                .map(|byte| match short {
                    true => format!("{byte:x}"),
                    false => format!("{byte:02x}"),
                })
                .collect()
        };
        kept == hex(false) || kept == hex(true)
    })
}

fn prisma(mut rows: Vec<Row>, files: Option<&[File]>) -> Vec<Migration> {
    let get = |row: &Row, name: &str| row.get(name).cloned().unwrap_or_default();
    rows.sort_by_key(|row| get(row, "started_at"));
    let mut ran = HashSet::new();
    let mut found = vec![];
    for row in rows {
        let name = get(&row, "migration_name");
        let file = files.and_then(|files| files.iter().find(|file| file.name == name));
        let log = row.get("logs").filter(|log| !log.trim().is_empty());
        let state = if row.contains_key("rolled_back_at") {
            State::RolledBack
        } else {
            ran.insert(name.clone());
            match file {
                _ if !row.contains_key("finished_at") && log.is_some() => State::Failed,
                _ if !row.contains_key("finished_at") => State::Unfinished,
                None if files.is_some() => State::Missing,
                Some(file) if !is_prisma_checksum(&file.text, &get(&row, "checksum")) => {
                    State::Changed
                }
                _ => State::Applied,
            }
        };
        found.push(Migration {
            state,
            version: None,
            name,
            file: file.map(|file| file.path.clone()),
            at: row.get("finished_at").or(row.get("started_at")).cloned(),
            log: log.cloned(),
        });
    }
    let files = files.unwrap_or_default().iter();
    found.extend(
        files
            .filter(|file| !ran.contains(&file.name))
            .map(|file| Migration {
                state: State::Pending,
                version: None,
                name: file.name.clone(),
                file: Some(file.path.clone()),
                at: None,
                log: None,
            }),
    );
    found
}

/// The version and the name: `20260101120000_add_users.rb`, or with the engine it comes from,
/// `20260101120000_add_users.shop.rb`.
fn rails_name(file: &str) -> Option<(&str, &str)> {
    let (version, name) = file.strip_suffix(".rb")?.split_once('_')?;
    let is_valid = |c: char| c.is_ascii_lowercase() || c.is_ascii_digit() || "_.".contains(c);
    let is_valid = name.chars().all(is_valid) && name.matches('.').count() < 2;
    let is_number = !version.is_empty() && version.bytes().all(|byte| byte.is_ascii_digit());
    (is_valid && is_number).then_some((version, name))
}

fn rails(rows: &[Row], files: Option<&[File]>) -> Vec<Migration> {
    let kept = rows.iter().filter_map(|row| row.get("version"));
    let mut ran: Vec<_> = kept.map(|text| (Version::parse(text), text)).collect();
    ran.sort();
    let mut found = vec![];
    let mut matched = HashSet::new();
    for (own, text) in &ran {
        let named = files.unwrap_or_default().iter().find_map(|file| {
            let (version, name) = rails_name(&file.name)?;
            (own.is_some() && Version::parse(version) == *own).then_some((file, name))
        });
        if let Some((file, _)) = named {
            matched.insert(&file.path);
        }
        found.push(Migration {
            state: match (files, named) {
                (Some(_), None) => State::Missing,
                _ => State::Applied,
            },
            version: Some((*text).clone()),
            name: named.map(|(_, name)| name.to_owned()).unwrap_or_default(),
            file: named.map(|(file, _)| file.path.clone()),
            at: None,
            log: None,
        });
    }
    let files = files.unwrap_or_default().iter();
    let waiting = files.filter(|file| !matched.contains(&file.path));
    let mut waiting: Vec<_> = waiting
        .filter_map(|file| Some((rails_name(&file.name)?, file)))
        .collect();
    waiting.sort_by_key(|((version, _), _)| Version::parse(version));
    found.extend(
        waiting
            .into_iter()
            .map(|((version, name), file)| Migration {
                state: State::Pending,
                version: Some(version.to_owned()),
                name: name.to_owned(),
                file: Some(file.path.clone()),
                at: None,
                log: None,
            }),
    );
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(cells: &[(&str, &str)]) -> Row {
        let cells = cells.iter();
        cells.map(|(a, b)| ((*a).into(), (*b).into())).collect()
    }

    fn file(name: &str, text: &str) -> File {
        File {
            path: name.into(),
            name: name.into(),
            text: text.into(),
        }
    }

    fn says(found: &[Migration]) -> Vec<String> {
        let one = |m: &Migration| {
            let version = m.version.as_deref().unwrap_or("-");
            format!("{:?} {version} {}", m.state, m.name)
        };
        found.iter().map(one).collect()
    }

    /// A row of Flyway: rank, version, description, type, checksum, success.
    fn ran(cells: [&str; 6]) -> Row {
        let names = [
            "installed_rank",
            "version",
            "description",
            "type",
            "checksum",
            "success",
        ];
        let cells: Vec<_> = names.into_iter().zip(cells).collect();
        let given = cells.into_iter().filter(|(_, cell)| !cell.is_empty());
        row(&given.collect::<Vec<_>>())
    }

    #[test]
    fn orders_versions_as_numbers() {
        let version = |text| Version::parse(text).unwrap();
        assert!(version("1.10") > version("1.9"));
        assert!(version("2") > version("1.9.9"));
        assert!(version("1_1") > version("1"));
        assert_eq!(version("001.0"), version("1"));
        assert!(version("20260101120000123456789012") > version("20260101120000"));
        for text in ["", "1.", "a", "1-2"] {
            assert_eq!(Version::parse(text), None, "{text}");
        }
    }

    #[test]
    fn counts_as_flyway_and_prisma_do() {
        // The usual check value of this CRC.
        assert_eq!(flyway_checksum("123456789"), 0xCBF4_3926_u32.cast_signed());
        for same in ["1234\n56789", "\u{feff}1234\r\n56789\r\n", "1234\r56789"] {
            assert_eq!(flyway_checksum(same), flyway_checksum("123456789"));
        }
        let kept = "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824";
        assert!(is_prisma_checksum("hello", kept));
        assert!(is_prisma_checksum(
            "hello",
            &kept.replace("0e", "e").replace("043362", "43362")
        ));
        assert!(!is_prisma_checksum("hello\n", kept));
    }

    #[test]
    fn reads_the_history_of_flyway() {
        let sum = |text| flyway_checksum(text).to_string();
        let same = sum("same");
        let rows = vec![
            ran(["10", "7", "broken", "SQL", "", "0"]),
            ran(["1", "1", "<< Flyway Baseline >>", "BASELINE", "", "1"]),
            ran(["2", "2", "add users", "SQL", &same, "1"]),
            ran(["3", "3.0", "edited", "SQL", "12", "t"]),
            ran(["4", "4", "gone", "SQL", "12", "true"]),
            ran(["5", "5", "in java", "JDBC", "", "1"]),
            ran(["6", "", "views", "SQL", "1", "1"]),
            ran(["7", "", "views", "SQL", &same, "1"]),
            ran(["8", "", "grants", "SQL", "1", "1"]),
            ran(["9", "", "with values", "SQL", "1", "1"]),
            ran(["11", "8", "back", "SQL", &same, "1"]),
            ran(["12", "8", "back", "UNDO_SQL", "", "1"]),
        ];
        let files = [
            file("V0_5__old.sql", ""),
            file("V02__add_users.sql", "same"),
            file("V2_1__late.sql", ""),
            file("V3__edited.sql", "other"),
            file("V7__broken.sql", ""),
            file("V8__back.sql", "same"),
            file("V10__next.sql", ""),
            file("B9__all.sql", ""),
            file("R__views.sql", "same"),
            file("R__grants.sql", "other"),
            file("R__with_values.sql", "${user}"),
            file("R__new.sql", ""),
        ];
        assert_eq!(
            says(&flyway(rows.clone(), Some(&files))),
            [
                "Applied 1 << Flyway Baseline >>",
                "Applied 2 add users",
                "Changed 3.0 edited",
                "Missing 4 gone",
                "Unchecked 5 in java",
                "Applied - views",
                "Again - grants",
                "Unchecked - with values",
                "Failed 7 broken",
                "Undone 8 back",
                "Covered 0.5 old",
                "Skipped 2.1 late",
                "Pending 8 back",
                "Pending 10 next",
                "Pending - new",
            ]
        );
        // Without files, nothing is said of them.
        let alone = says(&flyway(rows, None)).join("\n");
        assert!(
            !alone.contains("Missing") && !alone.contains("Changed"),
            "{alone}"
        );
        // Before anything ran, a baseline file replaces those up to it.
        assert_eq!(
            says(&flyway(vec![], Some(&files[5..8]))),
            ["Covered 8 back", "Pending 9 all", "Pending 10 next"]
        );
    }

    #[test]
    fn reads_the_history_of_prisma() {
        let hello = "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824";
        let ran = |name, at, cells: &[(&str, &str)]| {
            let mut all = vec![
                ("migration_name", name),
                ("started_at", at),
                ("checksum", hello),
            ];
            all.extend(cells);
            row(&all)
        };
        let rows = vec![
            ran("5_wait", "5", &[]),
            ran("1_init", "1", &[("finished_at", "1"), ("logs", "")]),
            ran("2_edit", "2", &[("finished_at", "2")]),
            ran("3_gone", "3", &[("finished_at", "3")]),
            ran(
                "4_fail",
                "4",
                &[("logs", "syntax"), ("rolled_back_at", "4")],
            ),
            ran("6_bad", "6", &[("logs", "syntax")]),
        ];
        let named = ["1_init", "2_edit", "4_fail", "5_wait", "6_bad", "7_new"];
        let files = named.map(|name| file(name, if name == "2_edit" { "x" } else { "hello" }));
        let found = prisma(rows, Some(&files));
        assert_eq!(
            says(&found),
            [
                "Applied - 1_init",
                "Changed - 2_edit",
                "Missing - 3_gone",
                "RolledBack - 4_fail",
                "Unfinished - 5_wait",
                "Failed - 6_bad",
                "Pending - 4_fail",
                "Pending - 7_new",
            ]
        );
        assert_eq!(found[5].log.as_deref(), Some("syntax"));
    }

    #[test]
    fn reads_the_history_of_rails() {
        let rows = ["20260102", "3", "20260101"].map(|version| row(&[("version", version)]));
        let files = [
            file("003_first.rb", ""),
            file("20260102_add_users.shop.rb", ""),
            file("20260103_next.rb", ""),
        ];
        assert_eq!(
            says(&rails(&rows, Some(&files))),
            [
                "Applied 3 first",
                "Missing 20260101 ",
                "Applied 20260102 add_users.shop",
                "Pending 20260103 next",
            ]
        );
        for name in ["add_users.rb", "1_Add.rb", "1_a.b.c.rb", "1_a.sql"] {
            assert_eq!(rails_name(name), None, "{name}");
        }
    }

    #[test]
    fn knows_the_tables_by_their_columns() {
        let columns = |names: &str| names.split(' ').map(str::to_owned).collect::<Vec<_>>();
        let rails = columns("version");
        assert_eq!(tool_of("app_schema_migrations", &rails), Some(Tool::Rails));
        assert_eq!(tool_of("version_migration", &rails), None);
        // The table of another tool.
        assert_eq!(
            tool_of("schema_migrations", &columns("version dirty")),
            None
        );
        let flyway = columns("installed_rank version description type script checksum success");
        assert_eq!(tool_of("my_migrations", &flyway), Some(Tool::Flyway));
        assert!(may_hold("_prisma_migrations") && may_hold("FLYWAY") && !may_hold("orders"));
    }

    #[test]
    fn finds_the_files_of_each_tool() {
        let folder = tempfile::tempdir().unwrap();
        let write = |name: &str| {
            let path = folder.path().join(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, "x").unwrap();
        };
        for name in [
            "V1__a.sql",
            "deep/R__b.sql",
            "U1__a.sql",
            "Vx__a.sql",
            "20260101_init/migration.sql",
            "migration_lock.toml",
            "20260101_a.rb",
        ] {
            write(name);
        }
        let names = |tool| -> Vec<String> {
            let found = files(tool, &[folder.path().to_owned()]).unwrap();
            found.into_iter().map(|file| file.name).collect()
        };
        assert_eq!(names(Tool::Flyway), ["R__b.sql", "V1__a.sql"]);
        assert_eq!(names(Tool::Prisma), ["20260101_init"]);
        assert_eq!(names(Tool::Rails), ["20260101_a.rb"]);
        assert!(files(Tool::Rails, &[folder.path().join("none")]).is_err());
    }
}
