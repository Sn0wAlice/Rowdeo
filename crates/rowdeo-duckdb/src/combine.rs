//! Joins two sources, or puts the rows of several ones after the other, in a DuckDB of its own.

use std::{
    fmt::Write as _,
    sync::{Arc, mpsc},
    thread,
    time::Duration,
};

use duckdb::{appender_params_from_iter, types::Value};
use rowdeo_core::{Batch, Canceller, Cell, Column, Error, Execution, Result, async_trait};
use serde::Deserialize;
use tokio::sync::oneshot;

use crate::{connection::text, scratch::Scratch};

/// Which rows a join keeps when the other side has none for them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Keep {
    Matched,
    Left,
    Right,
    All,
}

/// How the rows go together. The columns are those given to `add`.
#[derive(Debug, Clone, Copy)]
pub enum Plan {
    /// The columns of the first source, then those of the second one.
    Join(Keep),
    /// `distinct`: of the rows with the same key, only the first one stays.
    Stack { distinct: bool },
}

pub struct Row {
    /// `None` when it is like no other row.
    pub key: Option<u128>,
    pub cells: Vec<Cell>,
}

/// Its calls block.
pub struct Combination {
    scratch: Arc<Scratch>,
    /// How many columns each source has.
    widths: Vec<usize>,
}

impl Combination {
    pub fn new(widths: Vec<usize>) -> Result<Self> {
        let mut tables = String::new();
        for (source, width) in widths.iter().enumerate() {
            write!(
                tables,
                "CREATE TABLE s{source} (number UBIGINT, key UHUGEINT"
            )
            .ok();
            for column in 0..*width {
                write!(tables, ", c{column} VARCHAR").ok();
            }
            tables.push_str(");");
        }
        Ok(Self {
            scratch: Arc::new(Scratch::new(&tables)?),
            widths,
        })
    }

    pub async fn stop(&self) {
        self.scratch.stopped().await;
    }

    /// The next rows of a source. `first` is the number of the first one.
    pub fn add(&self, source: usize, first: u64, rows: Vec<Row>) -> Result<()> {
        self.scratch.run(|connection| {
            let mut appender = connection.appender(&format!("s{source}"))?;
            for (number, row) in (first..).zip(rows) {
                let key = row.key.map_or(Value::Null, Value::UHugeInt);
                let cells = row.cells.into_iter();
                let cells = cells.map(|cell| cell.map_or(Value::Null, Value::Text));
                let values = [Value::UBigInt(number), key].into_iter().chain(cells);
                appender.append_row(appender_params_from_iter(values))?;
            }
            appender.flush()
        })
    }

    fn sql(&self, plan: Plan) -> String {
        let columns = |source: usize| {
            let width = self.widths.get(source).copied().unwrap_or(0);
            (0..width).map(move |column| format!("s{source}.c{column}"))
        };
        match plan {
            Plan::Join(keep) => {
                let all: Vec<_> = columns(0).chain(columns(1)).collect();
                let join = match keep {
                    Keep::Matched => "INNER",
                    Keep::Left => "LEFT",
                    Keep::Right => "RIGHT",
                    Keep::All => "FULL",
                };
                format!(
                    "SELECT {} FROM s0 {join} JOIN s1 ON s0.key = s1.key
                    ORDER BY s0.number NULLS LAST, s1.number",
                    all.join(", ")
                )
            }
            Plan::Stack { distinct } => {
                let sources = 0..self.widths.len();
                let rows = |what: fn(&str) -> String| {
                    let parts = sources.clone().map(|source| {
                        let own = what(&columns(source).collect::<Vec<_>>().join(", "));
                        format!("SELECT {source} AS source, number, key{own} FROM s{source}")
                    });
                    parts.collect::<Vec<_>>().join(" UNION ALL ")
                };
                let width = self.widths.first().copied().unwrap_or(0);
                let names: Vec<_> = (0..width).map(|column| format!("c{column}")).collect();
                let first = if distinct {
                    // Without the values, which are large.
                    let keys = rows(|_| String::new());
                    format!(
                        "WHERE (source, number) IN (
                            SELECT unnest(min((source, number))) FROM ({keys}) GROUP BY key)"
                    )
                } else {
                    String::new()
                };
                format!(
                    "SELECT {} FROM ({}) {first} ORDER BY source, number",
                    names.join(", "),
                    rows(|columns| format!(", {columns}"))
                )
            }
        }
    }

    /// In the order of the first source, then of the others. `columns` describes them. To call
    /// once: when the rows are dropped, everything stops.
    pub fn read(&self, plan: Plan, columns: Vec<Column>) -> Result<Rows> {
        let (requests, inbox) = mpsc::channel();
        let (scratch, sql) = (self.scratch.clone(), self.sql(plan));
        let work = move || serve(&scratch, &sql, &inbox);
        let started = thread::Builder::new().name("combine".into()).spawn(work);
        let worker = started.map_err(|error| Error::Unsupported(error.to_string()))?;
        Ok(Rows {
            requests: Some(requests),
            worker,
            columns,
            scratch: self.scratch.clone(),
        })
    }
}

type Request = (usize, oneshot::Sender<Result<Batch>>);

/// The rows of a statement borrow it, so it lives here from its first batch to its last.
fn serve(scratch: &Scratch, sql: &str, requests: &mpsc::Receiver<Request>) {
    let Ok(mut request) = requests.recv() else {
        return;
    };
    scratch.hold(|connection| {
        let mut statement = match scratch.step(|| connection.prepare(sql)) {
            Ok(statement) => statement,
            Err(error) => return drop(request.1.send(Err(error))),
        };
        let mut parts = match scratch.step(|| statement.stream_arrow([])) {
            Ok(parts) => parts,
            Err(error) => return drop(request.1.send(Err(error))),
        };
        let mut pending = None;
        loop {
            let (max_rows, reply) = request;
            let batch = scratch.step(|| {
                let mut batch = Batch::default();
                while !batch.is_full(max_rows) {
                    let next = match pending.take() {
                        Some(pending) => Some(pending),
                        None => parts.next().transpose()?.map(|rows| (rows, 0)),
                    };
                    let Some((rows, at)) = next else {
                        batch.done = true;
                        break;
                    };
                    if at < rows.num_rows() {
                        batch.push(rows.columns().iter().map(|c| text(c, at)).collect());
                        pending = Some((rows, at + 1));
                    }
                }
                Ok(batch)
            });
            let more = matches!(&batch, Ok(batch) if !batch.done);
            reply.send(batch).ok();
            if !more {
                return;
            }
            request = match requests.recv() {
                Ok(request) => request,
                Err(_) => return,
            };
        }
    });
}

/// What was combined, batch by batch.
pub struct Rows {
    requests: Option<mpsc::Sender<Request>>,
    worker: thread::JoinHandle<()>,
    columns: Vec<Column>,
    scratch: Arc<Scratch>,
}

impl Drop for Rows {
    /// Waits for the thread, which has the temporary files: they must go before the process ends.
    fn drop(&mut self) {
        self.requests = None;
        while !self.worker.is_finished() {
            self.scratch.stop();
            thread::sleep(Duration::from_millis(1));
        }
    }
}

#[async_trait]
impl Execution for Rows {
    fn canceller(&self) -> Arc<dyn Canceller> {
        Arc::new(Stop(self.scratch.clone()))
    }

    async fn start(&mut self, _: &str) -> Result<Vec<Column>> {
        Ok(self.columns.clone())
    }

    async fn next_batch(&mut self, max_rows: usize) -> Result<Batch> {
        let (reply, answer) = oneshot::channel();
        let sent = self.requests.as_ref().map(|r| r.send((max_rows, reply)));
        if !matches!(sent, Some(Ok(()))) {
            return Err(Error::Cancelled);
        }
        answer.await.map_err(|_| Error::Cancelled)?
    }
}

struct Stop(Arc<Scratch>);

#[async_trait]
impl Canceller for Stop {
    async fn cancel(&self) -> Result<()> {
        self.0.stopped().await;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(key: Option<u128>, cells: &[&str]) -> Row {
        let cells = cells.iter().map(|text| Some((*text).to_owned())).collect();
        Row { key, cells }
    }

    async fn all(rows: &Combination, plan: Plan) -> Vec<String> {
        let mut read = rows.read(plan, vec![]).unwrap();
        let mut found = vec![];
        loop {
            let batch = read.next_batch(2).await.unwrap();
            assert!(batch.rows.len() <= 2);
            for row in batch.rows {
                let cells = row.iter().map(|cell| cell.as_deref().unwrap_or("-"));
                found.push(cells.collect::<Vec<_>>().join(" "));
            }
            if batch.done {
                return found;
            }
        }
    }

    #[tokio::test]
    async fn joins_in_the_order_of_the_left() {
        let make = || {
            let rows = Combination::new(vec![1, 2]).unwrap();
            let left = [(Some(2), "b"), (None, "null"), (Some(1), "a")];
            let left = left.map(|(key, text)| row(key, &[text]));
            rows.add(0, 1, left.into()).unwrap();
            let right = [(Some(1), "x"), (Some(3), "alone"), (None, "null")];
            let right = right.map(|(key, text)| row(key, &[text, "1"]));
            rows.add(1, 1, right.into()).unwrap();
            rows.add(1, 4, vec![row(Some(1), &["y", "2"])]).unwrap();
            rows
        };
        for (keep, expected) in [
            (Keep::Matched, &["a x 1", "a y 2"][..]),
            (Keep::Left, &["b - -", "null - -", "a x 1", "a y 2"]),
            (Keep::Right, &["a x 1", "a y 2", "- alone 1", "- null 1"]),
            (
                Keep::All,
                &[
                    "b - -",
                    "null - -",
                    "a x 1",
                    "a y 2",
                    "- alone 1",
                    "- null 1",
                ],
            ),
        ] {
            assert_eq!(all(&make(), Plan::Join(keep)).await, expected, "{keep:?}");
        }
    }

    #[tokio::test]
    async fn stacks_the_sources_one_after_the_other() {
        let make = || {
            let rows = Combination::new(vec![1, 1, 1]).unwrap();
            rows.add(2, 1, vec![row(Some(3), &["c"])]).unwrap();
            rows.add(1, 1, vec![row(Some(2), &["b"]), row(Some(1), &["a"])])
                .unwrap();
            rows.add(0, 1, vec![row(Some(1), &["a"]), row(Some(1), &["a"])])
                .unwrap();
            rows
        };
        let everything = all(&make(), Plan::Stack { distinct: false }).await;
        assert_eq!(everything, ["a", "a", "b", "a", "c"]);
        let distinct = all(&make(), Plan::Stack { distinct: true }).await;
        assert_eq!(distinct, ["a", "b", "c"]);
    }

    #[tokio::test]
    async fn stops() {
        let rows = Combination::new(vec![1, 1]).unwrap();
        // All the rows match all the others.
        for source in 0..2 {
            let same = (0..20_000).map(|_| row(Some(1), &["a"]));
            rows.add(source, 1, same.collect()).unwrap();
        }
        let mut read = rows.read(Plan::Join(Keep::Matched), vec![]).unwrap();
        let (batch, ()) = tokio::join!(read.next_batch(10), async {
            tokio::time::sleep(std::time::Duration::from_millis(200)).await;
            rows.stop().await;
        });
        assert!(matches!(batch, Err(Error::Cancelled)));
        assert!(matches!(rows.add(0, 1, vec![]), Err(Error::Cancelled)));
    }
}
