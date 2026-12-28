use std::{
    hash::{BuildHasher, RandomState},
    pin::Pin,
    sync::Arc,
};

use futures_util::StreamExt;
use rowdeo_core::{
    Batch, Canceller, Column, Error, Execution, Result, Transaction, Values, async_trait,
    lex::{Token, bind, tokens, verb},
};
use tokio_postgres::{
    CancelToken, RowStream, SimpleQueryMessage, SimpleQueryStream, Statement,
    error::{ErrorPosition, SqlState},
    types::{FromSql, Kind, Type},
};

use crate::{Connection, Connector, DIALECT, edit::Text, error};

/// Rows asked at once from a cursor. They are still read one by one.
const FETCH: &str = "FETCH 1000 FROM rowdeo_values";

pub struct PostgresExecution {
    connection: Connection,
    connector: Connector,
    rows: Option<Pin<Box<SimpleQueryStream>>>,
    returns_rows: bool,
    /// The rows come from a cursor, for a query with values.
    cursor: Option<Cursor>,
    written: Option<u64>,
    /// Those that it returns, all as texts.
    returned: Option<Pin<Box<RowStream>>>,
    /// The settings that hold the values of a `CALL`, to empty after it.
    lent: Vec<String>,
}

#[derive(Clone, Copy)]
struct Cursor {
    /// Its transaction is not one that the user opened.
    own: bool,
}

impl PostgresExecution {
    pub fn new(connection: Connection, connector: Connector) -> Self {
        Self {
            connection,
            connector,
            rows: None,
            returns_rows: false,
            cursor: None,
            written: None,
            returned: None,
            lent: vec![],
        }
    }

    async fn run(&self, sql: &str) -> Result<()> {
        self.connection
            .client
            .batch_execute(sql)
            .await
            .map_err(error)
    }

    /// Whether a transaction is open. When it has failed, that is an error.
    async fn inside(&self) -> std::result::Result<bool, tokio_postgres::Error> {
        let client = &self.connection.client;
        // Only a transaction takes a savepoint.
        match client.batch_execute("SAVEPOINT rowdeo_values").await {
            Ok(()) => client
                .batch_execute("RELEASE SAVEPOINT rowdeo_values")
                .await
                .map(|()| true),
            Err(refused) if refused.code() == Some(&SqlState::NO_ACTIVE_SQL_TRANSACTION) => {
                Ok(false)
            }
            Err(refused) => Err(refused),
        }
    }

    /// Opens a transaction, unless there is one: a cursor needs it.
    async fn ensure_transaction(&self) -> Result<bool> {
        if self.inside().await.map_err(error)? {
            return Ok(false);
        }
        self.run("BEGIN").await.map(|()| true)
    }

    /// What an error left of the statement before.
    fn forget(&mut self) {
        (self.rows, self.returned) = (None, None);
        (self.cursor, self.written) = (None, None);
    }

    /// Leaves no value of a `CALL` in the session, which a pooler may lend to others.
    async fn empty_settings(&mut self) {
        for name in std::mem::take(&mut self.lent) {
            // When it fails, the connection is lost or its transaction failed.
            let _ = self
                .run(&format!("SELECT set_config('{name}', '', false)"))
                .await;
        }
    }

    /// Gives what a procedure returns. That has no cursor, and no query can hold a CALL: the
    /// values are bound to settings, which the statement then reads.
    async fn call(&mut self, statement: &str, given: &Values, values: &[Text]) -> Result<()> {
        // In a transaction, they go away with it. Outside, the procedure may commit, so nothing
        // can hold both, and a pooler may send the CALL to another connection: with a name that
        // nobody else has, it is refused there, and never reads the value of somebody else.
        let local = self.inside().await.map_err(error)?;
        let run = RandomState::new().hash_one(0);
        let name = |n: usize| format!("rowdeo.v{run:016x}_{n}");
        for (index, Text(value)) in values.iter().enumerate() {
            let Some(value) = value else { continue };
            let name = name(index + 1);
            if !local {
                self.lent.push(name.clone());
            }
            let client = &self.connection.client;
            client
                .query("SELECT set_config($1, $2, $3)", &[&name, value, &local])
                .await
                .map_err(error)?;
        }
        let (sql, _) = bind(statement, DIALECT, given, false, |n| {
            match values[n - 1].0 {
                None => "NULL".into(),
                Some(_) => format!("current_setting('{}')", name(n)),
            }
        })?;
        let rows = self.connection.client.simple_query_raw(&sql).await;
        self.rows = Some(Box::pin(rows.map_err(|error| error_in(error, &sql))?));
        Ok(())
    }

    /// After the last row, or the last statement.
    async fn end(&mut self) -> Result<()> {
        self.rows = None;
        self.empty_settings().await;
        if let Some(cursor) = self.cursor.take() {
            self.run("CLOSE rowdeo_values").await?;
            if cursor.own && !self.connector.read_only {
                self.run("COMMIT").await?;
            }
        }
        if self.connector.read_only {
            // Keeps the effect of a SET for the next statements.
            self.run("COMMIT").await?;
        }
        Ok(())
    }
}

/// A text, or what `EXPLAIN (FORMAT JSON)` returns, which travels as one.
struct Printed(String);

impl<'a> FromSql<'a> for Printed {
    fn from_sql(
        _: &Type,
        raw: &'a [u8],
    ) -> std::result::Result<Self, Box<dyn std::error::Error + Sync + Send>> {
        Ok(Self(str::from_utf8(raw)?.to_owned()))
    }

    fn accepts(type_: &Type) -> bool {
        matches!(*type_, Type::TEXT | Type::JSON | Type::XML)
    }
}

/// With the line of the mistake. The server counts the characters.
fn error_in(failed: tokio_postgres::Error, sql: &str) -> Error {
    let position = failed.as_db_error().and_then(|error| error.position());
    let line = match position {
        Some(ErrorPosition::Original(position)) => {
            let before = sql.chars().take(*position as usize);
            Some(1 + before.filter(|c| *c == '\n').count())
        }
        _ => None,
    };
    error(failed).on_line(line)
}

#[async_trait]
impl Execution for PostgresExecution {
    fn canceller(&self) -> Arc<dyn Canceller> {
        Arc::new(PostgresCanceller {
            token: self.connection.client.cancel_token(),
            kill: self.connection.kill.clone(),
            connector: self.connector.clone(),
        })
    }

    async fn start(&mut self, statement: &str) -> Result<Vec<Column>> {
        self.forget();
        let client = &self.connection.client;
        if self.connector.read_only {
            let begin = client.batch_execute(self.connector.flavor.begin_read_only);
            begin.await.map_err(error)?;
        }
        // Gives the column types. It is also what keeps the user from leaving the transaction:
        // the server refuses to prepare several statements at once (`COMMIT; DELETE ...`).
        let prepared = client.prepare(statement).await;
        let columns = columns(&prepared.map_err(|error| error_in(error, statement))?);
        // The simple protocol returns every type as the server prints it, without any loss.
        let rows = client.simple_query_raw(statement).await.map_err(error)?;
        self.rows = Some(Box::pin(rows));
        self.returns_rows = !columns.is_empty();
        Ok(columns)
    }

    /// Values only go with the extended protocol, and texts as the server prints them only come
    /// with the simple one. A cursor has both: opened with one, read with the other.
    async fn start_with(&mut self, statement: &str, given: &Values) -> Result<Vec<Column>> {
        self.forget();
        if self.connector.read_only {
            self.run(self.connector.flavor.begin_read_only).await?;
        }
        let client = &self.connection.client;
        let (sql, values) = bind(statement, DIALECT, given, false, |n| format!("${n}"))?;
        let values: Vec<_> = values.into_iter().map(Text).collect();
        let prepared = client.prepare(&sql).await;
        let prepared = prepared.map_err(|error| error_in(error, &sql))?;
        let columns = columns(&prepared);
        self.returns_rows = !columns.is_empty();
        if columns.is_empty() {
            let written = client.execute_raw(&prepared, &values).await;
            self.written = Some(written.map_err(|error| error_in(error, &sql))?);
            return Ok(columns);
        }
        if verb(statement, DIALECT) == "CALL" {
            let called = self.call(statement, given, &values).await;
            if called.is_err() {
                self.empty_settings().await;
            }
            return called.map(|()| columns);
        }
        // Texts already, and nothing takes its rows from it.
        if tokens(statement, DIALECT)
            .find(Token::is_code)
            .is_some_and(|word| word.is(&["EXPLAIN"]))
        {
            let rows = client.query_raw(&prepared, &values).await;
            self.returned = Some(Box::pin(rows.map_err(|error| error_in(error, &sql))?));
            return Ok(columns);
        }
        // ponytail: `WITH ... DELETE ... RETURNING ... SELECT` has no cursor either: the server
        // refuses it. Its rows would have to be read as `edit.rs` prints them.
        match &*verb(statement, DIALECT) {
            "INSERT" | "UPDATE" | "DELETE" | "MERGE" => {
                // No cursor for these. Such a part of a query always runs whole, and has no order
                // to lose. `concat` gives the text that the server prints.
                let names: Vec<_> = (1..=columns.len()).map(|n| format!("c{n}")).collect();
                let texts: Vec<_> = names
                    .iter()
                    .map(|name| {
                        format!("CASE WHEN {name} IS DISTINCT FROM NULL THEN concat({name}) END")
                    })
                    .collect();
                let (names, texts) = (names.join(", "), texts.join(", "));
                let sql =
                    format!("WITH written ({names}) AS ({sql}\n) SELECT {texts} FROM written");
                let rows = client.query_raw(&sql, &values).await.map_err(error)?;
                self.returned = Some(Box::pin(rows));
            }
            _ => {
                let own = !self.connector.read_only && self.ensure_transaction().await?;
                let sql = format!("DECLARE rowdeo_values NO SCROLL CURSOR FOR {sql}");
                let declared = client.execute_raw(&sql, &values).await;
                declared.map_err(|error| error_in(error, &sql))?;
                self.cursor = Some(Cursor { own });
                let rows = client.simple_query_raw(FETCH).await.map_err(error)?;
                self.rows = Some(Box::pin(rows));
            }
        }
        Ok(columns)
    }

    async fn next_batch(&mut self, max_rows: usize) -> Result<Batch> {
        let mut batch = Batch::default();
        if let Some(written) = self.written.take() {
            batch.affected = Some(written);
            self.end().await?;
            batch.done = true;
            return Ok(batch);
        }
        if let Some(rows) = &mut self.returned {
            while !batch.is_full(max_rows) {
                let Some(row) = rows.next().await.transpose().map_err(error)? else {
                    self.returned = None;
                    self.end().await?;
                    batch.done = true;
                    break;
                };
                let cells = (0..row.len()).map(|index| row.try_get::<_, Option<Printed>>(index));
                let cells = cells.map(|cell| Ok(cell?.map(|Printed(text)| text)));
                batch.push(cells.collect::<Result<_, _>>().map_err(error)?);
            }
            return Ok(batch);
        }
        let Some(rows) = &mut self.rows else {
            return Err(Error::Unsupported("no statement is running".into()));
        };
        // Of the last FETCH.
        let mut fetched = 0;
        while !batch.is_full(max_rows) {
            let message = match rows.next().await.transpose() {
                Ok(message) => message,
                Err(failed) => {
                    self.rows = None;
                    self.empty_settings().await;
                    return Err(error(failed));
                }
            };
            match message {
                Some(SimpleQueryMessage::Row(row)) => {
                    let cells = (0..row.len()).map(|i| Ok(row.try_get(i)?.map(str::to_owned)));
                    batch.push(cells.collect::<Result<_, _>>().map_err(error)?);
                }
                Some(SimpleQueryMessage::CommandComplete(count)) => {
                    batch.affected = (!self.returns_rows).then_some(count);
                    fetched = count;
                }
                Some(_) => {}
                None if self.cursor.is_some() && fetched > 0 => {
                    let more = self.connection.client.simple_query_raw(FETCH).await;
                    *rows = Box::pin(more.map_err(error)?);
                    fetched = 0;
                }
                None => {
                    self.end().await?;
                    batch.done = true;
                    break;
                }
            }
        }
        Ok(batch)
    }

    async fn transaction(&mut self) -> Result<Transaction> {
        match self.inside().await {
            Ok(true) => Ok(Transaction::Open),
            Ok(false) => Ok(Transaction::None),
            Err(refused) if refused.code() == Some(&SqlState::IN_FAILED_SQL_TRANSACTION) => {
                Ok(Transaction::Failed)
            }
            Err(refused) => Err(error(refused)),
        }
    }
}

fn columns(prepared: &Statement) -> Vec<Column> {
    let columns = prepared.columns().iter().map(|column| Column {
        name: column.name().to_owned(),
        type_name: type_name(column.type_()),
    });
    columns.collect()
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
    kill: Option<String>,
    connector: Connector,
}

#[async_trait]
impl Canceller for PostgresCanceller {
    async fn cancel(&self) -> Result<()> {
        let kill = self.kill.as_deref();
        self.connector.cancel(&self.token, kill).await
    }
}
