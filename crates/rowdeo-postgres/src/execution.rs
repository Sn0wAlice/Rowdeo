use std::{pin::Pin, sync::Arc};

use futures_util::StreamExt;
use rowdeo_core::{Batch, Canceller, Column, Error, Execution, Result, async_trait};
use tokio_postgres::{
    CancelToken, SimpleQueryMessage, SimpleQueryStream,
    types::{Kind, Type},
};

use crate::{Connection, Connector, error};

pub struct PostgresExecution {
    connection: Connection,
    connector: Connector,
    rows: Option<Pin<Box<SimpleQueryStream>>>,
    returns_rows: bool,
}

impl PostgresExecution {
    pub fn new(connection: Connection, connector: Connector) -> Self {
        Self {
            connection,
            connector,
            rows: None,
            returns_rows: false,
        }
    }
}

#[async_trait]
impl Execution for PostgresExecution {
    fn canceller(&self) -> Arc<dyn Canceller> {
        Arc::new(PostgresCanceller {
            token: self.connection.client.cancel_token(),
            connector: self.connector.clone(),
        })
    }

    async fn start(&mut self, statement: &str) -> Result<Vec<Column>> {
        let client = &self.connection.client;
        if self.connector.read_only {
            // `default_transaction_read_only` alone can be turned off by a simple SET. A
            // read-only transaction cannot be made read-write once it has read something.
            client
                .batch_execute("BEGIN READ ONLY; SELECT 1")
                .await
                .map_err(error)?;
        }
        // Gives the column types. It is also what keeps the user from leaving the transaction:
        // the server refuses to prepare several statements at once (`COMMIT; DELETE ...`).
        let prepared = client.prepare(statement).await.map_err(error)?;
        let columns: Vec<_> = prepared
            .columns()
            .iter()
            .map(|column| Column {
                name: column.name().to_owned(),
                type_name: type_name(column.type_()),
            })
            .collect();
        // The simple protocol returns every type as the server prints it, without any loss.
        let rows = client.simple_query_raw(statement).await.map_err(error)?;
        self.rows = Some(Box::pin(rows));
        self.returns_rows = !columns.is_empty();
        Ok(columns)
    }

    async fn next_batch(&mut self, max_rows: usize) -> Result<Batch> {
        let mut batch = Batch::default();
        let Some(rows) = &mut self.rows else {
            return Err(Error::Unsupported("no statement is running".into()));
        };
        while !batch.is_full(max_rows) {
            match rows.next().await.transpose().map_err(error)? {
                Some(SimpleQueryMessage::Row(row)) => {
                    let cells = (0..row.len()).map(|i| Ok(row.try_get(i)?.map(str::to_owned)));
                    batch.push(cells.collect::<Result<_, _>>().map_err(error)?);
                }
                Some(SimpleQueryMessage::CommandComplete(count)) => {
                    batch.affected = (!self.returns_rows).then_some(count);
                }
                Some(_) => {}
                None => {
                    self.rows = None;
                    if self.connector.read_only {
                        // Keeps the effect of a SET for the next statements.
                        let commit = self.connection.client.batch_execute("COMMIT");
                        commit.await.map_err(error)?;
                    }
                    batch.done = true;
                    break;
                }
            }
        }
        Ok(batch)
    }
}

/// `int4[]` rather than the internal `_int4`.
fn type_name(type_: &Type) -> String {
    match type_.kind() {
        Kind::Array(member) => format!("{}[]", type_name(member)),
        _ => type_.name().to_owned(),
    }
}

struct PostgresCanceller {
    token: CancelToken,
    connector: Connector,
}

#[async_trait]
impl Canceller for PostgresCanceller {
    async fn cancel(&self) -> Result<()> {
        self.connector.cancel(&self.token).await
    }
}
