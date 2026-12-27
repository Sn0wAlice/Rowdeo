//! One connection to a server: messages of the MongoDB protocol, and the guard of read-only.

use std::{
    net::{Shutdown, TcpStream as Socket},
    sync::Arc,
    time::Duration,
};

use bson::{Bson, Document, RawDocumentBuf, doc};
use rowdeo_core::{ConnectConfig, Error, READ_ONLY_REFUSAL, Result, Tls, tls_config};
use rustls::pki_types::ServerName;
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt},
    net::TcpStream,
    time::timeout,
};
use tokio_rustls::TlsConnector;

use crate::scram::Scram;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
/// The only kind of message since MongoDB 6.
const MESSAGE: i32 = 2013;
/// The header, the flags, and the kind of what follows.
const HEAD: usize = 21;
/// `maxMessageSizeBytes` of every server.
const LONGEST: usize = 48_000_000;

const AUTHENTICATION_FAILED: i32 = 18;
const UNAUTHORIZED: i32 = 13;
/// A read concern on a command that does not only read.
const INVALID_OPTIONS: i32 = 72;
/// `$out` or `$merge` before the end of a pipeline.
const NOT_LAST: i32 = 40601;

/// Opens connections with the user's settings.
#[derive(Clone)]
pub struct Connector {
    pub config: ConnectConfig,
    /// `None` for plaintext.
    tls: Option<(TlsConnector, ServerName<'static>)>,
}

trait Stream: AsyncRead + AsyncWrite + Unpin + Send + Sync {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send + Sync> Stream for T {}

pub struct Client {
    stream: Box<dyn Stream>,
    /// Closes the connection at any time.
    pub socket: Arc<Socket>,
    last_id: i32,
    /// Between a question and the end of its answer. If nobody waited for it, nothing else can be
    /// asked here.
    asking: bool,
    /// The server must refuse to write.
    guarded: bool,
    /// Its server only answers to those who accept data that may be a little old.
    secondary: bool,
    /// Its server is not alone: several writes can be all or nothing.
    pub transactions: bool,
}

/// What Rowdeo asks for itself, with nothing that the user wrote. These commands only read, and
/// most of them do not accept a read concern.
pub enum Catalog<'a> {
    Build,
    Databases,
    /// All of them, or one.
    Collections(Option<&'a str>),
    /// How a collection was made.
    Options(&'a str),
    Indexes(&'a str),
}

/// A result that the server sends in several times.
#[derive(Debug, Clone)]
pub struct Cursor {
    /// 0 once all is read.
    pub id: i64,
    pub database: String,
    pub collection: String,
}

impl Connector {
    pub fn new(config: ConnectConfig) -> Result<Self> {
        let tls = match config.tls {
            Tls::Verify => {
                let host = ServerName::try_from(config.host.clone())
                    .map_err(|_| Error::Connection("this host name is not valid".into()))?;
                Some((TlsConnector::from(Arc::new(tls_config()?)), host))
            }
            Tls::Disable => None,
        };
        Ok(Self { config, tls })
    }

    pub async fn connect(&self) -> Result<Client> {
        timeout(CONNECT_TIMEOUT, self.open())
            .await
            .map_err(|_| Error::Connection("the server did not answer in time".into()))?
    }

    /// The accounts are usually in `admin`, and sometimes in the database that they can read.
    async fn open(&self) -> Result<Client> {
        let config = &self.config;
        let client = self.greet().await?;
        if config.user.is_empty() {
            return Ok(client);
        }
        let own = config.database.as_deref().filter(|name| *name != "admin");
        match (self.log_in(client, "admin").await, own) {
            (Err(Error::Server { code, .. }), Some(own))
                if code.as_deref() == Some(&*AUTHENTICATION_FAILED.to_string()) =>
            {
                self.log_in(self.greet().await?, own).await
            }
            (done, _) => done,
        }
    }

    async fn greet(&self) -> Result<Client> {
        let stream = TcpStream::connect((&*self.config.host, self.config.port))
            .await
            .map_err(io_error)?;
        stream.set_nodelay(true).map_err(io_error)?;
        let stream = stream.into_std().map_err(io_error)?;
        let socket = Arc::new(stream.try_clone().map_err(io_error)?);
        let stream = TcpStream::from_std(stream).map_err(io_error)?;
        let stream: Box<dyn Stream> = match &self.tls {
            Some((tls, host)) => {
                let stream = tls.connect(host.clone(), stream).await.map_err(|error| {
                    Error::Connection(format!("error performing TLS handshake: {error}"))
                })?;
                Box::new(stream)
            }
            None => Box::new(stream),
        };
        let mut client = Client {
            stream,
            socket,
            last_id: 0,
            asking: false,
            guarded: self.config.read_only,
            secondary: false,
            transactions: false,
        };
        let hello = client
            .ask(
                "admin",
                doc! {
                    "hello": 1,
                    "client": {
                        "driver": { "name": "Rowdeo", "version": env!("CARGO_PKG_VERSION") },
                        "os": { "type": std::env::consts::OS },
                    },
                },
            )
            .await?;
        client.secondary = matches!(hello.get_bool("isWritablePrimary"), Ok(false));
        // A replica set, or the router of a sharded cluster.
        client.transactions =
            hello.contains_key("setName") || matches!(hello.get_str("msg"), Ok("isdbgrid"));
        Ok(client)
    }

    async fn log_in(&self, mut client: Client, database: &str) -> Result<Client> {
        let scram = Scram::new(&self.config.user)?;
        let start = doc! {
            "saslStart": 1,
            "mechanism": "SCRAM-SHA-256",
            "payload": bytes(scram.first()),
            "options": { "skipEmptyExchange": true },
        };
        let answer = client.ask(database, start).await?;
        let proof = scram.prove(self.config.password.expose(), &payload(&answer)?)?;
        let conversation = answer.get("conversationId").cloned();
        let next = |message: String| {
            doc! {
                "saslContinue": 1,
                "conversationId": conversation.clone(),
                "payload": bytes(message),
            }
        };
        let answer = client.ask(database, next(proof.message.clone())).await?;
        proof.check(&payload(&answer)?)?;
        if !answer.get_bool("done").unwrap_or(false) {
            client.ask(database, next(String::new())).await?;
        }
        Ok(client)
    }
}

impl Client {
    /// Runs a command that holds something of the user. Nothing else sends one, so that none can
    /// miss the guard.
    pub async fn run(&mut self, database: &str, mut command: Document) -> Result<Document> {
        if self.guarded {
            guard(&mut command)?;
        }
        if self.secondary {
            command.insert("$readPreference", doc! { "mode": "primaryPreferred" });
        }
        let guarded = self.guarded;
        self.ask(database, command)
            .await
            .map_err(|error| if guarded { explain(error) } else { error })
    }

    /// The next documents of a cursor.
    pub async fn more(&mut self, cursor: &mut Cursor, size: i32) -> Result<Vec<Document>> {
        let command = doc! {
            "getMore": cursor.id,
            "collection": &cursor.collection,
            "batchSize": size,
        };
        let database = cursor.database.clone();
        let (next, documents) = opened(self.ask(&database, command).await?)?;
        cursor.id = next.id;
        Ok(documents)
    }

    pub async fn catalog(&mut self, database: &str, catalog: Catalog<'_>) -> Result<Vec<Document>> {
        let command = match catalog {
            Catalog::Build => return Ok(vec![self.ask("admin", doc! { "buildInfo": 1 }).await?]),
            Catalog::Databases => {
                let command = doc! { "listDatabases": 1, "nameOnly": true };
                let answer = self.ask("admin", command).await?;
                return documents(answer.get("databases"));
            }
            // With these two, no right on the whole database is needed.
            Catalog::Collections(name) => doc! {
                "listCollections": 1,
                "nameOnly": true,
                "authorizedCollections": true,
                "filter": name.map(|name| doc! { "name": { "$eq": name } }).unwrap_or_default(),
            },
            Catalog::Options(name) => {
                doc! { "listCollections": 1, "filter": { "name": { "$eq": name } } }
            }
            Catalog::Indexes(name) => doc! { "listIndexes": name },
        };
        let (mut cursor, mut all) = opened(self.ask(database, command).await?)?;
        while cursor.id != 0 {
            all.extend(self.more(&mut cursor, 1000).await?);
        }
        Ok(all)
    }

    /// Whether the server refuses to write when it is asked to. Some that speak this protocol
    /// ignore it. Both commands write nothing, even there.
    pub async fn check_guard(&mut self, database: &str) -> Result<()> {
        let concern = self.run(database, doc! { "ping": 1 }).await;
        // One stage that lets nothing through comes first.
        let merge = doc! {
            "aggregate": "rowdeo_check",
            "pipeline": [{ "$match": { "$expr": false } }, { "$merge": "rowdeo_check" }],
            "cursor": {},
        };
        let last = self.run(database, merge).await;
        for (answer, expected) in [
            (concern, &[INVALID_OPTIONS][..]),
            // The rights of the user may be read first.
            (last, &[NOT_LAST, UNAUTHORIZED]),
        ] {
            match answer {
                Err(Error::Server { code, .. })
                    if expected
                        .iter()
                        .any(|expected| code.as_deref() == Some(&*expected.to_string())) => {}
                Err(error @ Error::Connection(_)) => return Err(error),
                _ => {
                    return Err(Error::Unsupported(
                        "This server does not refuse to write when Rowdeo asks for it, so it is not the MongoDB you chose. Rowdeo cannot open it as read-only.".into(),
                    ));
                }
            }
        }
        Ok(())
    }

    /// Whether another question can be asked.
    pub fn is_usable(&self) -> bool {
        !self.asking
    }

    async fn ask(&mut self, database: &str, mut command: Document) -> Result<Document> {
        if self.asking {
            return Err(Error::Connection("the connection is closed".into()));
        }
        self.asking = true;
        command.insert("$db", database);
        let body = command.to_vec().map_err(unreadable)?;
        let length = HEAD + body.len();
        if length > LONGEST {
            self.asking = false;
            return Err(Error::Unsupported("this command is too long".into()));
        }
        self.last_id = self.last_id.wrapping_add(1);
        let mut message = Vec::with_capacity(length);
        // Its length, its number, what it answers to, its kind, then no flags.
        for number in [length as i32, self.last_id, 0, MESSAGE, 0] {
            message.extend(number.to_le_bytes());
        }
        message.push(0);
        message.extend(body);
        self.stream.write_all(&message).await.map_err(io_error)?;
        self.stream.flush().await.map_err(io_error)?;

        let mut head = [0; HEAD];
        self.stream.read_exact(&mut head).await.map_err(io_error)?;
        let number = |at: usize| i32::from_le_bytes([0, 1, 2, 3].map(|i| head[at + i]));
        let length = usize::try_from(number(0)).unwrap_or(0);
        // 5 is an empty document. No flag is expected, since none was sent.
        let expected = (HEAD + 5..=LONGEST).contains(&length)
            && (number(8), number(12), number(16), head[20]) == (self.last_id, MESSAGE, 0, 0);
        if !expected {
            return Err(Error::Connection(
                "the answer is not one of MongoDB: check the port".into(),
            ));
        }
        let mut body = vec![0; length - HEAD];
        self.stream.read_exact(&mut body).await.map_err(io_error)?;
        self.asking = false;
        // ponytail: of two fields with the same name in a document, only the last one is kept.
        // MongoDB drivers cannot write that; read `RawDocument` instead if somebody meets it.
        let answer = RawDocumentBuf::from_bytes(body)
            .and_then(Document::try_from)
            .map_err(unreadable)?;
        match number_of(answer.get("ok")) {
            Some(1) => Ok(answer),
            _ => Err(refusal(&answer)),
        }
    }
}

impl Drop for Client {
    /// The server stops the running command when its client is gone.
    fn drop(&mut self) {
        self.socket.shutdown(Shutdown::Both).ok();
    }
}

/// Makes the server refuse to write, whatever the command and the rights of the user.
///
/// - It accepts this read concern on commands that only read, and on `aggregate`.
/// - It accepts `$out` and `$merge` at the end of a pipeline only, and nowhere below.
/// - In a transaction, the read concern is the one of the transaction, and it accepts it on a
///   command that writes too: none goes through here.
fn guard(command: &mut Document) -> Result<()> {
    if command.contains_key("txnNumber") {
        return Err(Error::Unsupported(
            "a read-only connection has no transactions".into(),
        ));
    }
    let explained = command.get_document_mut("explain").is_ok();
    let inner = match command.get_document_mut("explain") {
        Ok(inner) if explained => inner,
        _ => &mut *command,
    };
    if inner.contains_key("aggregate")
        && let Ok(pipeline) = inner.get_array_mut("pipeline")
    {
        pipeline.push(Bson::Document(doc! { "$match": {} }));
    }
    command.insert("readConcern", doc! { "level": "majority" });
    Ok(())
}

/// Says why the server refused what the guard is for.
fn explain(error: Error) -> Error {
    match error {
        Error::Server {
            code,
            message,
            line,
        } if code.as_deref() == Some(&*NOT_LAST.to_string())
            || message.contains("does not support { readConcern") =>
        {
            Error::Server {
                code,
                message: format!("{READ_ONLY_REFUSAL}\n{message}"),
                line,
            }
        }
        other => other,
    }
}

/// The first documents of a cursor, and how to get the others.
pub fn opened(mut answer: Document) -> Result<(Cursor, Vec<Document>)> {
    let odd = || Error::Unsupported("the server did not answer with documents".into());
    let Some(Bson::Document(mut cursor)) = answer.remove("cursor") else {
        return Err(odd());
    };
    let batch = cursor
        .remove("firstBatch")
        .or_else(|| cursor.remove("nextBatch"));
    let (database, collection) = cursor
        .get_str("ns")
        .ok()
        .and_then(|name| name.split_once('.'))
        .ok_or_else(odd)?;
    let cursor = Cursor {
        id: cursor.get_i64("id").map_err(|_| odd())?,
        database: database.into(),
        collection: collection.into(),
    };
    Ok((cursor, documents(batch.as_ref())?))
}

fn documents(values: Option<&Bson>) -> Result<Vec<Document>> {
    let values = values.and_then(Bson::as_array);
    let documents = values.map(|all| all.iter().map(|one| one.as_document().cloned()).collect());
    documents
        .flatten()
        .ok_or_else(|| Error::Unsupported("the server did not answer with documents".into()))
}

/// Servers write the same number as an integer or as a double.
pub fn number_of(value: Option<&Bson>) -> Option<i64> {
    match value? {
        Bson::Int32(number) => Some(i64::from(*number)),
        Bson::Int64(number) => Some(*number),
        Bson::Double(number) => Some(*number as i64),
        _ => None,
    }
}

pub fn refusal(answer: &Document) -> Error {
    Error::Server {
        code: number_of(answer.get("code")).map(|code| code.to_string()),
        message: answer
            .get_str("errmsg")
            .unwrap_or("the server refused without saying why")
            .into(),
        line: None,
    }
}

fn bytes(text: String) -> bson::Binary {
    bson::Binary {
        subtype: bson::spec::BinarySubtype::Generic,
        bytes: text.into_bytes(),
    }
}

fn payload(answer: &Document) -> Result<String> {
    let payload = answer.get_binary_generic("payload").ok();
    payload
        .and_then(|bytes| String::from_utf8(bytes.clone()).ok())
        .ok_or_else(|| Error::Connection("authentication failed: no answer to read".into()))
}

fn unreadable(error: bson::error::Error) -> Error {
    Error::Unsupported(format!("this document cannot be read or written: {error}"))
}

fn io_error(error: std::io::Error) -> Error {
    Error::Connection(format!("error connecting to server: {error}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn guards_every_command() {
        let concern = doc! { "level": "majority" };
        let mut find = doc! { "find": "t", "filter": { "pipeline": [] } };
        guard(&mut find).unwrap();
        assert_eq!(
            find,
            doc! { "find": "t", "filter": { "pipeline": [] }, "readConcern": concern.clone() }
        );
        // What the command says of it does not count.
        let out = doc! { "aggregate": "t", "pipeline": [{ "$out": "o" }], "readConcern": {} };
        let kept = doc! {
            "aggregate": "t",
            "pipeline": [{ "$out": "o" }, { "$match": {} }],
            "readConcern": concern.clone(),
        };
        let mut guarded = out.clone();
        guard(&mut guarded).unwrap();
        assert_eq!(guarded, kept);
        let mut explained = doc! { "explain": out };
        guard(&mut explained).unwrap();
        let inner = explained.get_document("explain").unwrap();
        assert_eq!(inner.get_array("pipeline").unwrap().len(), 2);
        assert_eq!(explained.get_document("readConcern").unwrap(), &concern);
        assert!(guard(&mut doc! { "insert": "t", "txnNumber": 1_i64 }).is_err());
    }
}
