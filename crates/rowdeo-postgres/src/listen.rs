//! `LISTEN`: what other connections send with `NOTIFY`, as rows that never end.

use std::{
    collections::VecDeque,
    future::poll_fn,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::Duration,
};

use rowdeo_core::{Batch, Canceller, Column, Error, Execution, Result, async_trait};
use tokio::{
    io::{AsyncRead, AsyncWrite},
    sync::Notify,
    task::JoinHandle,
};
use tokio_postgres::{AsyncMessage, Notification, error::SqlState};

use crate::{Connection, Connector, error, quote};

/// Messages that wait to be read: 40 MB at worst, since the server limits each one to 8000 bytes.
const WAITING: usize = 5000;

/// What the connection receives. The socket is always read: a listener that falls behind would
/// fill the queue of the server, and `NOTIFY` would then fail for everyone.
#[derive(Default)]
pub struct Inbox {
    received: Mutex<Received>,
    changed: Notify,
}

#[derive(Default)]
struct Received {
    /// With their numbers, from 1.
    waiting: VecDeque<(u64, Notification)>,
    count: u64,
    /// Why no more will come.
    end: Option<Error>,
}

impl Inbox {
    fn lock(&self) -> MutexGuard<'_, Received> {
        self.received.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn add(&self, notification: Notification) {
        let mut received = self.lock();
        received.count += 1;
        if received.waiting.len() == WAITING {
            // The oldest one, so that the next number read says that some are missing.
            received.waiting.pop_front();
        }
        let number = received.count;
        received.waiting.push_back((number, notification));
        drop(received);
        self.changed.notify_one();
    }

    fn end(&self, error: Error) {
        self.lock().end = Some(error);
        self.changed.notify_one();
    }
}

/// Runs a connection until it closes. Without an inbox, nobody listens to its messages.
pub fn drive<S, T>(
    mut io: tokio_postgres::Connection<S, T>,
    inbox: Option<Arc<Inbox>>,
) -> JoinHandle<()>
where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
    T: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    tokio::spawn(async move {
        let end = loop {
            match (poll_fn(|cx| io.poll_message(cx)).await, &inbox) {
                (Some(Ok(AsyncMessage::Notification(message))), Some(inbox)) => inbox.add(message),
                (Some(Ok(_)), _) => {}
                (Some(Err(lost)), _) => break error(lost),
                (None, _) => break Error::Connection("the server closed the connection".into()),
            }
        };
        if let Some(inbox) = inbox {
            inbox.end(end);
        }
    })
}

pub struct PostgresListening {
    /// Closed on drop, which is how to stop listening.
    _connection: Connection,
    inbox: Arc<Inbox>,
}

impl PostgresListening {
    pub async fn open(
        connector: &Connector,
        database: &str,
        channels: &[String],
    ) -> Result<PostgresListening> {
        if channels.is_empty() {
            return Err(Error::Unsupported(
                "there is no channel to listen to".into(),
            ));
        }
        let inbox = Arc::new(Inbox::default());
        let mut connector = connector.clone();
        connector.inbox = Some(inbox.clone());
        // It never has to write, whatever the connection allows.
        connector.read_only = true;
        // A silent channel must not hide that the server is gone.
        let config = &mut connector.config;
        config.keepalives_idle(Duration::from_secs(30));
        config.keepalives_interval(Duration::from_secs(10));
        config.keepalives_retries(3);
        let connection = connector.connect(Some(database)).await?;
        let client = &connection.client;
        let listen: Vec<_> = channels
            .iter()
            .map(|name| format!("LISTEN {}", quote(name)))
            .collect();
        let listened = client.batch_execute(&listen.join("; ")).await;
        listened.map_err(|refused| match refused.as_db_error() {
            // A standby says this too. Making the connection read-write would change nothing.
            Some(db) if *db.code() == SqlState::READ_ONLY_SQL_TRANSACTION => Error::Server {
                code: Some(db.code().code().to_owned()),
                message: db.message().to_owned(),
                line: None,
            },
            _ => error(refused),
        })?;
        // The server cuts long names with a mere notice, and a pooler may lose the statement.
        let heard = client.query("SELECT pg_listening_channels()", &[]).await;
        let heard = heard.map_err(error)?;
        let heard: Vec<String> = heard
            .iter()
            .map(|row| row.try_get(0))
            .collect::<Result<_, _>>()
            .map_err(error)?;
        if let Some(name) = channels.iter().find(|name| !heard.contains(name)) {
            return Err(Error::Unsupported(format!(
                "The server does not listen to the channel {name}.\nIts name may be too long: PostgreSQL keeps 63 bytes. Or a connection pooler is in the way: connect to the server itself."
            )));
        }
        Ok(Self {
            _connection: connection,
            inbox,
        })
    }
}

#[async_trait]
impl Execution for PostgresListening {
    fn canceller(&self) -> Arc<dyn Canceller> {
        Arc::new(Idle)
    }

    async fn start(&mut self, _statement: &str) -> Result<Vec<Column>> {
        let columns = [
            ("number", "int8"),
            ("channel", "text"),
            ("payload", "text"),
            ("pid", "int4"),
        ];
        let columns = columns.map(|(name, type_name)| Column {
            name: name.into(),
            type_name: type_name.into(),
        });
        Ok(columns.into())
    }

    /// Waits for a message, then takes all those that are there.
    async fn next_batch(&mut self, max_rows: usize) -> Result<Batch> {
        loop {
            let mut batch = Batch::default();
            {
                let mut received = self.inbox.lock();
                while !batch.is_full(max_rows)
                    && let Some((number, message)) = received.waiting.pop_front()
                {
                    batch.push(vec![
                        Some(number.to_string()),
                        Some(message.channel().to_owned()),
                        Some(message.payload().to_owned()),
                        Some(message.process_id().to_string()),
                    ]);
                }
                if !batch.rows.is_empty() {
                    return Ok(batch);
                }
                if let Some(end) = received.end.take() {
                    return Err(end);
                }
            }
            self.inbox.changed.notified().await;
        }
    }
}

/// No statement runs on the server while it listens.
struct Idle;

#[async_trait]
impl Canceller for Idle {
    async fn cancel(&self) -> Result<()> {
        Ok(())
    }
}
