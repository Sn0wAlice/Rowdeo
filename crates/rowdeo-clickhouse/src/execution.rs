use std::{
    collections::HashSet,
    net::{Shutdown, TcpStream as Socket},
    sync::Arc,
    vec,
};

use futures_util::{Stream, StreamExt};
use nativeclick::{Client, NativeclickError, QueryOptions, Type, Value, block::Block};
use rowdeo_core::{
    Batch, Canceller, Column, Error, Execution, Result, Values, async_trait,
    lex::{Kind, Token, tokens},
    value_of,
};

use crate::{Connection, DIALECT, error, introspect::text_pairs, text};

type Blocks = Box<dyn Stream<Item = Result<Block, NativeclickError>> + Send + Unpin>;

pub struct ClickHouseExecution {
    connection: Connection,
    running: Option<Running>,
}

struct Running {
    blocks: Blocks,
    types: Vec<Type>,
    /// Columns of the last block, being read.
    columns: Vec<vec::IntoIter<Value>>,
}

impl ClickHouseExecution {
    pub fn new(connection: Connection) -> Self {
        Self {
            connection,
            running: None,
        }
    }

    /// `client` is the one of the connection, with the values of the statement.
    async fn launch(&mut self, client: Client, statement: &str) -> Result<Vec<Column>> {
        let described = describe(&client, statement).await;
        let mut names = HashSet::new();
        if let Some((name, _)) = described.iter().find(|(name, _)| !names.insert(name)) {
            // The client library keeps only one of them, which would silently hide data.
            return Err(Error::Unsupported(format!(
                "several columns are named \"{name}\": give them different names with AS"
            )));
        }

        let mut blocks: Blocks = Box::new(client.query_raw(statement).await.map_err(error)?);
        // The first block with columns describes the result. Writes have none.
        let first = loop {
            match blocks.next().await.transpose().map_err(error)? {
                Some(block) if block.column_types.is_empty() => {}
                block => break block,
            }
        };
        let (mut columns, mut types) = (vec![], vec![]);
        let mut data = vec![];
        if let Some(block) = first {
            for (i, (name, type_)) in block.column_types.into_iter().enumerate() {
                let known = described.get(i).filter(|(known, _)| *known == name);
                let (type_name, type_) = known
                    .and_then(|(_, text)| Some((text.clone(), text.parse().ok()?)))
                    .unwrap_or_else(|| (type_.to_string(), type_));
                columns.push(Column { name, type_name });
                types.push(type_);
            }
            data = block
                .column_data
                .into_values()
                .map(Vec::into_iter)
                .collect();
        }
        self.running = Some(Running {
            blocks,
            types,
            columns: data,
        });
        Ok(columns)
    }
}

/// ClickHouse has its own way to write them, with a type: `{name:UInt64}`. `:name` would not do,
/// since `a ? b :c` and `json.a.:Int64` mean something else.
pub fn parameters(statement: &str) -> Vec<String> {
    let code: Vec<_> = tokens(statement, DIALECT).filter(Token::is_code).collect();
    let mut names: Vec<String> = vec![];
    for part in code.windows(4) {
        let [open, name, colon, type_] = part else {
            continue;
        };
        let is_one = open.text == "{"
            && name.kind == Kind::Word
            && colon.text == ":"
            && type_.kind == Kind::Word;
        if is_one && !names.iter().any(|known| known == name.text) {
            names.push(name.text.to_owned());
        }
    }
    names
}

#[async_trait]
impl Execution for ClickHouseExecution {
    fn canceller(&self) -> Arc<dyn Canceller> {
        Arc::new(ClickHouseCanceller(self.connection.socket.clone()))
    }

    async fn start(&mut self, statement: &str) -> Result<Vec<Column>> {
        self.launch(self.connection.client.clone(), statement).await
    }

    async fn start_with(&mut self, statement: &str, values: &Values) -> Result<Vec<Column>> {
        let mut options = QueryOptions::new();
        for name in parameters(statement) {
            options = match value_of(values, &name)? {
                Some(text) => options.param_string(name, text),
                // As in the files with tabs.
                None => options.param(name, "\\N"),
            };
        }
        let client = self.connection.client.with_options(options);
        self.launch(client, statement).await
    }

    async fn next_batch(&mut self, max_rows: usize) -> Result<Batch> {
        let mut batch = Batch::default();
        let Some(running) = &mut self.running else {
            return Err(Error::Unsupported("no statement is running".into()));
        };
        while !batch.is_full(max_rows) {
            let row: Option<Vec<_>> = running.columns.iter_mut().map(Iterator::next).collect();
            if let Some(row) = row.filter(|row| !row.is_empty()) {
                let cells = row.iter().zip(&running.types);
                batch.push(
                    cells
                        .map(|(value, type_)| text::cell(value, type_))
                        .collect(),
                );
                continue;
            }
            match running.blocks.next().await.transpose().map_err(error)? {
                Some(block) => {
                    running.columns = block
                        .column_data
                        .into_values()
                        .map(Vec::into_iter)
                        .collect();
                }
                None => {
                    self.running = None;
                    batch.done = true;
                    break;
                }
            }
        }
        Ok(batch)
    }
}

/// Names and types of the columns of a SELECT, as the server writes them; empty for the other
/// statements. The server only analyses the query.
async fn describe(client: &Client, statement: &str) -> Vec<(String, String)> {
    // FORMAT means nothing here, and is refused in a subquery.
    let mut words = statement.rsplitn(3, char::is_whitespace);
    let query = match (words.next(), words.next(), words.next()) {
        (Some(_), Some(word), Some(query)) if word.eq_ignore_ascii_case("format") => query,
        _ => statement,
    };
    // The line break ends a comment. An invalid statement gets its error when it runs.
    let sql = format!("DESCRIBE TABLE ({query}\n)");
    let mut columns = text_pairs(client, &sql).await.unwrap_or_default();
    // Dates without a time zone are in the one of the session, which the client takes for UTC.
    // ponytail: misses a `SETTINGS session_timezone` inside the query; the type shown stays true.
    if columns
        .iter()
        .any(|(_, type_name)| text::with_time_zone(type_name, "UTC") != *type_name)
        && let Ok(zones) = text_pairs(client, "SELECT timezone(), ''").await
        && let Some((zone, _)) = zones.first()
    {
        for (_, type_name) in &mut columns {
            *type_name = text::with_time_zone(type_name, zone);
        }
    }
    columns
}

struct ClickHouseCanceller(Arc<Socket>);

#[async_trait]
impl Canceller for ClickHouseCanceller {
    /// The server stops a query as soon as its connection closes. Unlike KILL QUERY, this needs
    /// no privilege, and reaches the right server behind a load balancer.
    async fn cancel(&self) -> Result<()> {
        // Fails only when the connection is already closed.
        self.0.shutdown(Shutdown::Both).ok();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_its_own_parameters() {
        let sql =
            "select {a:UInt8}, { b : Array(String) }, {a:UInt8}, {'x': y}, '{c:String}', 1 ? 2 :d";
        assert_eq!(parameters(sql), ["a", "b"]);
    }
}
