//! What a server does now: its sessions, who waits for whom, a few figures, its replication. And
//! what cost it the most, where it counts that. It shows the statements of other people, so nothing
//! of it is ever kept. Ending a session is reviewed first, and only happens to the one that the
//! user saw.

use serde::{Deserialize, Serialize};

use crate::{Cell, Error, Planned, Result, Session};

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Activity {
    /// Without the connection that reads them.
    pub sessions: Vec<Running>,
    /// `None` where the server does not say who waits for whom.
    pub locks: Option<Vec<Lock>>,
    pub figures: Vec<Figure>,
    /// `None` where Rowdeo does not read it.
    pub replication: Option<Replication>,
    /// What is missing, and why.
    pub notes: Vec<String>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum State {
    Running,
    /// It does nothing, but its transaction is open and keeps its locks.
    Open,
    Idle,
    /// The account may not know.
    #[default]
    Hidden,
}

/// A session of the server, or a statement where it only shows those.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Running {
    /// What ends it.
    pub id: String,
    /// When it began, as the server writes it: servers use their numbers again.
    pub began: String,
    pub user: Option<String>,
    pub database: Option<String>,
    pub application: Option<String>,
    pub client: Option<String>,
    pub state: State,
    /// How long it has been in this state.
    pub seconds: Option<f64>,
    /// How long its transaction has been open.
    pub transaction: Option<f64>,
    /// What it waits for, in the words of the server.
    pub waits: Option<String>,
    /// The last one when it does not run.
    pub statement: Option<String>,
    pub ends: &'static [End],
}

impl Running {
    /// From the fields above, in order, as texts. The state is `running`, `open`, `idle` or null.
    pub fn read(row: Vec<Cell>, ends: &'static [End]) -> Self {
        let mut cells = row
            .into_iter()
            .map(|cell| cell.map(|text| text.trim().to_owned()))
            .map(|cell| cell.filter(|text| !text.is_empty()));
        let mut next = || cells.next().flatten();
        let seconds = |cell: Cell| cell?.parse().ok().map(|time: f64| time.max(0.0));
        Self {
            id: next().unwrap_or_default(),
            began: next().unwrap_or_default(),
            user: next(),
            database: next(),
            application: next(),
            client: next(),
            state: match next().as_deref() {
                Some("running") => State::Running,
                Some("open") => State::Open,
                Some("idle") => State::Idle,
                _ => State::Hidden,
            },
            seconds: seconds(next()),
            transaction: seconds(next()),
            waits: next(),
            statement: next(),
            ends,
        }
    }
}

/// A session that waits for a lock.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Lock {
    /// Its `id`.
    pub waiting: String,
    /// Who holds it: an `id`, or words when it is no session. Empty when the server does not say.
    pub by: Vec<String>,
    /// The table, in the words of the server.
    pub on: Option<String>,
    pub mode: Option<String>,
}

impl Lock {
    /// From rows of a session, one that it waits for, the table and the mode.
    pub fn gather(rows: Vec<Vec<Cell>>) -> Vec<Self> {
        let mut locks: Vec<Self> = vec![];
        for row in rows {
            let mut cells = row.into_iter();
            let mut next = || cells.next().flatten();
            let (waiting, by, on, mode) = (next().unwrap_or_default(), next(), next(), next());
            let same = |lock: &&mut Self| (&lock.waiting, &lock.on) == (&waiting, &on);
            if let Some(lock) = locks.iter_mut().find(same) {
                lock.by.extend(by.filter(|by| !lock.by.contains(by)));
            } else {
                let by = by.into_iter().collect();
                locks.push(Self {
                    waiting,
                    by,
                    on,
                    mode,
                });
            }
        }
        locks
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Unit {
    Count,
    Bytes,
    Percent,
    Seconds,
    /// It only goes up: what matters is how fast.
    Total,
    TotalBytes,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Figure {
    pub name: &'static str,
    pub value: f64,
    /// What the server allows.
    pub limit: Option<f64>,
    pub unit: Unit,
}

impl Figure {
    /// `None` when the server gave no number.
    pub fn read(name: &'static str, unit: Unit, value: Option<&str>) -> Option<Self> {
        Some(Self {
            name,
            unit,
            value: value?.trim().parse().ok()?,
            limit: None,
        })
    }

    /// The share of `part` in both. `None` before there is anything to count.
    pub fn share(name: &'static str, part: f64, rest: f64) -> Option<Self> {
        (part + rest > 0.0).then_some(Self {
            name,
            unit: Unit::Percent,
            value: 100.0 * part / (part + rest),
            limit: None,
        })
    }

    pub fn of(self, limit: Option<&str>) -> Self {
        let limit = limit.and_then(|limit| limit.parse().ok());
        Self {
            limit: limit.filter(|&limit: &f64| limit > 0.0),
            ..self
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Replication {
    /// What this server is to the others, in one sentence.
    pub role: String,
    pub links: Vec<Link>,
}

/// Another server, a slot, or a replicated table.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Link {
    pub name: String,
    /// In the words of the server.
    pub state: Option<String>,
    pub seconds: Option<f64>,
    pub bytes: Option<f64>,
    pub problem: Option<String>,
}

/// Goes on without what the server refuses to show, and says so.
fn part<T: Default>(notes: &mut Vec<String>, what: &str, read: Result<T>) -> Result<T> {
    match read {
        Err(Error::Server { message, .. }) => {
            notes.push(format!("{what}: {message}"));
            Ok(T::default())
        }
        read => read,
    }
}

impl Activity {
    pub fn part<T: Default>(&mut self, what: &str, read: Result<T>) -> Result<T> {
        part(&mut self.notes, what, read)
    }
}

/// How many statements `Session::heaviest` gives at most.
pub const HEAVIEST: usize = 50;

/// In characters. An `INSERT` can hold megabytes.
const LONGEST: usize = 10_000;

/// The statements that took the most time in all, as the server counted them: the longest first.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Heaviest {
    pub statements: Vec<Heavy>,
    /// What the counters cover, in one sentence.
    pub covers: String,
    /// What is missing, and why. Where the server counts nothing: how to make it count.
    pub notes: Vec<String>,
}

/// All the runs of the same statement, whatever its values.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Heavy {
    pub statement: String,
    pub user: Option<String>,
    pub database: Option<String>,
    pub runs: f64,
    /// Of all the runs.
    pub seconds: f64,
    /// The longest run.
    pub slowest: Option<f64>,
    /// Rows or documents, of all the runs.
    pub read: Option<f64>,
    pub returned: Option<f64>,
}

impl Heavy {
    /// From the fields above, in order, as texts.
    pub fn read(row: Vec<Cell>) -> Self {
        let mut cells = row.into_iter();
        let mut next = || cells.next().flatten().filter(|text| !text.is_empty());
        let number = |cell: Cell| cell?.trim().parse::<f64>().ok();
        Self {
            statement: Self::cut(next().unwrap_or_default().trim()),
            user: next(),
            database: next(),
            runs: number(next()).unwrap_or(0.0),
            seconds: number(next()).unwrap_or(0.0),
            slowest: number(next()),
            read: number(next()),
            returned: number(next()),
        }
    }

    pub fn cut(statement: &str) -> String {
        match statement.char_indices().nth(LONGEST) {
            Some((end, _)) => format!("{}…", &statement[..end]),
            None => statement.into(),
        }
    }
}

impl Heaviest {
    pub fn part<T: Default>(&mut self, what: &str, read: Result<T>) -> Result<T> {
        part(&mut self.notes, what, read)
    }

    /// For those that are read one database at a time.
    pub fn keep_heaviest(&mut self) {
        self.statements
            .sort_by(|a, b| b.seconds.total_cmp(&a.seconds));
        self.statements.truncate(HEAVIEST);
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum End {
    /// Its session goes on.
    Statement,
    Session,
}

/// What the user saw of it, which must still be true.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Seen {
    pub began: String,
    pub statement: Option<String>,
    pub seconds: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Review {
    #[serde(flatten)]
    pub plan: Planned,
    pub session: Running,
    pub seen: Seen,
}

/// Writes nothing.
pub async fn review(session: &dyn Session, id: &str, end: End) -> Result<Review> {
    let sessions = session.activity().await?.sessions;
    let found = sessions.into_iter().find(|running| running.id == id);
    let found = found
        .ok_or_else(|| Error::Unsupported("It is already gone: read the activity again.".into()))?;
    if !found.ends.contains(&end) {
        return Err(Error::Unsupported(
            "Rowdeo cannot do this on this database".into(),
        ));
    }
    if end == End::Statement && matches!(found.state, State::Idle | State::Open) {
        return Err(Error::Unsupported("Its statement is already over.".into()));
    }
    Ok(Review {
        plan: session.plan_end(id, end)?,
        seen: Seen {
            began: found.began.clone(),
            statement: found.statement.clone(),
            seconds: found.seconds,
        },
        session: found,
    })
}

/// Whether what runs now is what was seen: the same statement, for longer.
fn is_same(now: &Seen, seen: &Seen, end: End) -> bool {
    let longer = match (now.seconds, seen.seconds) {
        // Some servers count in whole seconds, and round.
        (Some(now), Some(seen)) => now + 1.0 >= seen,
        _ => true,
    };
    now.began == seen.began && (end == End::Session || now.statement == seen.statement && longer)
}

/// Ends what was reviewed, or nothing.
// ponytail: a statement that ends in the milliseconds between this check and the order lets the next
// one of the same session be cancelled. No server here takes both in one step.
pub async fn end(session: &dyn Session, id: &str, end: End, sql: &str, seen: &Seen) -> Result<()> {
    let now = review(session, id, end).await?;
    if now.plan.sql != sql || !is_same(&now.seen, seen, end) {
        return Err(Error::Unsupported(
            "It is not the one you reviewed any more. Nothing was done: read the activity again."
                .into(),
        ));
    }
    session.end(id, end).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_ends_what_was_seen() {
        let seen = |began: &str, statement: &str, seconds| Seen {
            began: began.into(),
            statement: Some(statement.into()),
            seconds: Some(seconds),
        };
        let first = seen("noon", "SELECT 1", 60.0);
        for (now, statement, session) in [
            (seen("noon", "SELECT 1", 65.0), true, true),
            // Another statement, or the same again.
            (seen("noon", "SELECT 2", 65.0), false, true),
            (seen("noon", "SELECT 1", 2.0), false, true),
            // Another session with the same number.
            (seen("one", "SELECT 1", 65.0), false, false),
        ] {
            assert_eq!(is_same(&now, &first, End::Statement), statement, "{now:?}");
            assert_eq!(is_same(&now, &first, End::Session), session, "{now:?}");
        }
    }

    #[test]
    fn keeps_the_heaviest() {
        let row = |statement: &str, seconds: &str| {
            let cells = [statement, "ada", "", "3", seconds, "1.5"];
            Heavy::read(cells.map(|cell| Some(cell.to_owned())).to_vec())
        };
        let long = "é".repeat(LONGEST + 1);
        let mut found = Heaviest {
            statements: vec![row(" a ", "2"), row(&long, "10.5")],
            ..Heaviest::default()
        };
        found.statements.extend(vec![row("b", "1"); HEAVIEST]);
        found.keep_heaviest();
        assert_eq!(found.statements.len(), HEAVIEST);
        let [first, second, ..] = &*found.statements else {
            panic!()
        };
        assert_eq!(first.statement.chars().count(), LONGEST + 1);
        assert!(first.statement.ends_with('…'));
        assert_eq!((&*second.statement, second.seconds), ("a", 2.0));
        assert_eq!((second.runs, second.slowest), (3.0, Some(1.5)));
        assert_eq!((&second.database, second.read), (&None, None));
    }

    #[test]
    fn gathers_the_rows_of_a_lock() {
        let row = |cells: [&str; 3]| cells.map(|cell| Some(cell.to_owned())).to_vec();
        let locks = Lock::gather(vec![
            row(["1", "2", "t"]),
            row(["1", "3", "t"]),
            row(["1", "3", "t"]),
            row(["4", "1", "t"]),
        ]);
        let found = locks.iter().map(|lock| (&*lock.waiting, lock.by.join(" ")));
        assert_eq!(
            found.collect::<Vec<_>>(),
            [("1", "2 3".into()), ("4", "1".into())]
        );
    }
}
