use std::{
    collections::VecDeque,
    net::{Shutdown, TcpStream as Socket},
    sync::Arc,
};

use bson::{Bson, Document, doc};
use rowdeo_core::{Batch, Canceller, Column, Error, Execution, Result, async_trait};

use crate::{
    client::{Client, Cursor, number_of, opened},
    command::{self, Answer, BATCH},
    value::Table,
    write,
};

pub struct MongoExecution {
    client: Client,
    /// The one that `db` stands for.
    database: String,
    shape: Shape,
    running: Option<Running>,
}

/// Where the columns come from.
pub enum Shape {
    /// The first documents of each statement.
    Free,
    /// The same, for a page of this many: when it is full, others may follow with other fields.
    Page(u32),
    /// The pages before this one.
    Next(Vec<Column>),
}

struct Running {
    table: Table,
    /// Of a statement that writes.
    affected: Option<u64>,
    cursor: Option<Cursor>,
    /// Already here, still to be read.
    documents: VecDeque<Document>,
}

impl MongoExecution {
    pub fn new(client: Client, database: String, shape: Shape) -> Self {
        Self {
            client,
            database,
            shape,
            running: None,
        }
    }
}

#[async_trait]
impl Execution for MongoExecution {
    fn canceller(&self) -> Arc<dyn Canceller> {
        Arc::new(MongoCanceller(self.client.socket.clone()))
    }

    async fn start(&mut self, statement: &str) -> Result<Vec<Column>> {
        self.running = None;
        let command = command::read(statement)?;
        let database = command.database.as_ref().unwrap_or(&self.database);
        if command.answer == Answer::Written {
            let answer = self.client.run(database, command.body.clone()).await;
            let answer = answer.map_err(|error| match write::may_have_started(&error) {
                true => write::told(&command.body, 0, error),
                false => error,
            })?;
            let outcome = write::outcome(&answer);
            if let Some(error) = outcome.error {
                return Err(match outcome.is_written {
                    true => error,
                    false => write::told(&command.body, outcome.count, error),
                });
            }
            self.running = Some(Running {
                table: Table::default(),
                affected: Some(outcome.count),
                cursor: None,
                documents: VecDeque::new(),
            });
            return Ok(vec![]);
        }
        let mut answer = self.client.run(database, command.body).await?;
        let (cursor, documents) = match command.answer {
            Answer::Documents => {
                let (cursor, documents) = opened(answer)?;
                (Some(cursor).filter(|cursor| cursor.id != 0), documents)
            }
            Answer::Count => {
                // Nothing to count gives no document.
                let count = match answer.contains_key("cursor") {
                    true => opened(answer)?
                        .1
                        .first()
                        .and_then(|one| number_of(one.get("n"))),
                    false => number_of(answer.get("n")),
                };
                let count = count.unwrap_or(0);
                (None, vec![doc! { "count": count }])
            }
            Answer::Values(field) => {
                let values = match answer.remove("values") {
                    Some(Bson::Array(values)) => values,
                    _ => vec![],
                };
                let row = |value| Document::from_iter([(field.clone(), value)]);
                (None, values.into_iter().map(row).collect())
            }
            Answer::Plan => {
                // What every answer has.
                for field in ["ok", "$clusterTime", "operationTime"] {
                    answer.remove(field);
                }
                (None, vec![answer])
            }
            // Dealt with above.
            Answer::Written => (None, vec![]),
        };
        let table = match &self.shape {
            Shape::Next(columns) => Table::of(columns),
            Shape::Page(limit) if documents.len() >= *limit as usize => {
                Table::new(&documents, true)
            }
            _ => Table::new(&documents, cursor.is_some()),
        };
        let columns = table.columns.clone();
        self.running = Some(Running {
            table,
            affected: None,
            cursor,
            documents: documents.into(),
        });
        Ok(columns)
    }

    async fn next_batch(&mut self, max_rows: usize) -> Result<Batch> {
        let mut batch = Batch::default();
        let Some(running) = &mut self.running else {
            return Err(Error::Unsupported("no statement is running".into()));
        };
        while !batch.is_full(max_rows) {
            if let Some(document) = running.documents.pop_front() {
                let row = running.table.row(document);
                let at = batch.rows.len();
                let missing = row.missing.into_iter().map(|column| (at, column));
                batch.missing.extend(missing);
                batch.push(row.cells);
                continue;
            }
            let Some(cursor) = &mut running.cursor else {
                batch.affected = running.affected;
                self.running = None;
                batch.done = true;
                break;
            };
            running.documents = self.client.more(cursor, BATCH).await?.into();
            if cursor.id == 0 {
                running.cursor = None;
            }
        }
        Ok(batch)
    }
}

pub struct MongoCanceller(pub Arc<Socket>);

#[async_trait]
impl Canceller for MongoCanceller {
    /// The server stops a command as soon as its connection closes, which needs no right.
    // ponytail: a cursor that waits to be read again stays there until the server forgets it, after
    // ten minutes. Send `killCursors` on another connection if they turn out to be too many.
    async fn cancel(&self) -> Result<()> {
        // Fails only when the connection is already closed.
        self.0.shutdown(Shutdown::Both).ok();
        Ok(())
    }
}
