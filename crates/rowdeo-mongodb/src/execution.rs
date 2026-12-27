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
};

pub struct MongoExecution {
    client: Client,
    /// The one that `db` stands for.
    database: String,
    running: Option<Running>,
}

struct Running {
    table: Table,
    cursor: Option<Cursor>,
    /// Already here, still to be read.
    documents: VecDeque<Document>,
}

impl MongoExecution {
    pub fn new(client: Client, database: String) -> Self {
        Self {
            client,
            database,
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
        let mut answer = self.client.run(database, command.body).await?;
        let (cursor, documents) = match command.answer {
            Answer::Documents => {
                let (cursor, documents) = opened(answer)?;
                (Some(cursor).filter(|cursor| cursor.id != 0), documents)
            }
            Answer::Count => {
                let count = number_of(answer.get("n")).unwrap_or(0);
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
        };
        let table = Table::new(&documents, cursor.is_some());
        let columns = table.columns.clone();
        self.running = Some(Running {
            table,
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
                batch.push(running.table.row(document));
                continue;
            }
            let Some(cursor) = &mut running.cursor else {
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

struct MongoCanceller(Arc<Socket>);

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
