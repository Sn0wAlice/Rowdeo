//! The libSQL server, over its HTTP protocol (Hrana 3).
//! https://github.com/tursodatabase/libsql/blob/main/docs/HTTP_V3_SPEC.md

use std::{
    net::{Shutdown, TcpStream as Socket},
    sync::Arc,
    time::Duration,
};

use base64::{Engine, engine::general_purpose::STANDARD as BASE64};
use http_body_util::{BodyExt, Full, Limited};
use hyper::{
    Method, Request, StatusCode,
    body::{Bytes, Incoming},
    client::conn::http1::{self, SendRequest},
    header::{AUTHORIZATION, CONTENT_TYPE, HOST, HeaderValue, USER_AGENT},
};
use hyper_util::rt::TokioIo;
use rowdeo_core::{
    Batch, Canceller, Column, ConnectConfig, Error, Execution, Result, Tls, Values, async_trait,
    tls_config,
};
use rusqlite::types::Value;
use rustls::pki_types::ServerName;
use serde::Deserialize;
use serde_json::{Value as Json, json};
use tokio::{net::TcpStream, runtime::Handle, time::timeout};
use tokio_rustls::TlsConnector;

use crate::{Connection, file::type_name, value};

pub struct Server {
    host: String,
    port: u16,
    /// `None` for plaintext.
    tls: Option<(TlsConnector, ServerName<'static>)>,
    authorization: Option<HeaderValue>,
    /// Which database it is, on a server that has several.
    host_header: HeaderValue,
}

impl Server {
    pub fn new(config: ConnectConfig) -> Result<Self> {
        let bad_host = |_| Error::Connection("this host name is not valid".into());
        let tls = match config.tls {
            Tls::Verify => {
                let host = ServerName::try_from(config.host.clone())
                    .map_err(|_| Error::Connection("this host name is not valid".into()))?;
                Some((TlsConnector::from(Arc::new(tls_config()?)), host))
            }
            Tls::Disable => None,
        };
        let password = config.password.expose();
        let authorization = if !config.user.is_empty() {
            let pair = format!("{}:{password}", config.user);
            Some(format!("Basic {}", BASE64.encode(pair)))
        } else if !password.is_empty() {
            Some(format!("Bearer {password}"))
        } else {
            None
        };
        // The error of `HeaderValue` does not quote the value.
        let authorization = authorization
            .map(|text| HeaderValue::from_str(text.trim()))
            .transpose()
            .map_err(|_| Error::Connection("this token has characters that no token has".into()))?;
        let host_header = match (&tls, config.port) {
            _ if config.host.contains(':') => format!("[{}]:{}", config.host, config.port),
            (Some(_), 443) | (None, 80) => config.host.clone(),
            _ => format!("{}:{}", config.host, config.port),
        };
        Ok(Self {
            host_header: HeaderValue::from_str(&host_header).map_err(bad_host)?,
            host: config.host,
            port: config.port,
            tls,
            authorization,
        })
    }

    /// Where requests go, and a second handle to close it at any time.
    pub async fn dial(&self) -> Result<(Sender, Arc<Socket>)> {
        let stream = TcpStream::connect((&*self.host, self.port)).await;
        let stream = stream.and_then(|stream| {
            stream.set_nodelay(true)?;
            stream.into_std()
        });
        let stream = stream.map_err(connection_error)?;
        let socket = stream.try_clone().map_err(connection_error)?;
        let stream = TcpStream::from_std(stream).map_err(connection_error)?;
        let sender = match &self.tls {
            Some((tls, host)) => {
                let stream = tls.connect(host.clone(), stream).await.map_err(|error| {
                    Error::Connection(format!("error performing TLS handshake: {error}"))
                })?;
                open(stream).await?
            }
            None => open(stream).await?,
        };
        Ok((sender, Arc::new(socket)))
    }

    /// With the token, if there is one.
    pub fn request(
        &self,
        method: Method,
        path: &str,
        body: String,
    ) -> Result<Request<Full<Bytes>>> {
        let mut request = Request::builder()
            .method(method)
            .uri(path)
            .header(HOST, &self.host_header)
            .header(USER_AGENT, "Rowdeo")
            .header(CONTENT_TYPE, "application/json");
        if let Some(authorization) = &self.authorization {
            request = request.header(AUTHORIZATION, authorization);
        }
        request.body(Full::from(body)).map_err(connection_error)
    }

    pub async fn connect(&self) -> Result<ServerConnection> {
        let (sender, socket) = self.dial().await?;
        Ok(ServerConnection {
            sender: Some(sender),
            socket,
            host: self.host_header.clone(),
            authorization: self.authorization.clone(),
            baton: None,
            answer: None,
            returns_rows: false,
        })
    }
}

pub type Sender = SendRequest<Full<Bytes>>;

async fn open(
    stream: impl tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send + 'static,
) -> Result<Sender> {
    let (sender, connection) = http1::handshake(TokioIo::new(stream))
        .await
        .map_err(connection_error)?;
    // Ends with the socket.
    tokio::spawn(async { drop(connection.await) });
    Ok(sender)
}

pub fn connection_error(error: impl std::error::Error) -> Error {
    let mut message = format!("error talking to the server: {error}");
    let mut source = error.source();
    while let Some(cause) = source {
        message.push_str(&format!(": {cause}"));
        source = cause.source();
    }
    Error::Connection(message)
}

/// The server keeps a SQLite connection for it, and finds it again with the baton.
/// It has 128 of them for everyone, and forgets one after 10 seconds: `drop` gives it back at once.
pub struct ServerConnection {
    /// `None` once dropped.
    sender: Option<Sender>,
    socket: Arc<Socket>,
    host: HeaderValue,
    authorization: Option<HeaderValue>,
    baton: Option<String>,
    answer: Option<Answer>,
    returns_rows: bool,
}

impl Drop for ServerConnection {
    /// The server stops the running statement when its client is gone.
    fn drop(&mut self) {
        let request = self.baton.take().filter(|_| self.answer.is_none());
        let request = request.and_then(|baton| {
            let body = json!({ "baton": baton, "requests": [{ "type": "close" }] });
            self.request("/v3/pipeline", &body).ok()
        });
        let socket = self.socket.clone();
        match (request, self.sender.take(), Handle::try_current()) {
            (Some(request), Some(mut sender), Ok(runtime)) => {
                runtime.spawn(async move {
                    let close = async {
                        sender.ready().await?;
                        sender.send_request(request).await
                    };
                    drop(timeout(CLOSE_TIMEOUT, close).await);
                    socket.shutdown(Shutdown::Both).ok();
                });
            }
            _ => drop(socket.shutdown(Shutdown::Both)),
        }
    }
}

const CLOSE_TIMEOUT: Duration = Duration::from_secs(5);

/// Lines of JSON, read as they come.
struct Answer {
    body: Incoming,
    read: Vec<u8>,
    /// Start of the first line not used yet.
    at: usize,
}

#[derive(Deserialize)]
struct Opened {
    baton: Option<String>,
    base_url: Option<String>,
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum Entry {
    StepBegin {
        cols: Vec<ServerColumn>,
    },
    Row {
        row: Vec<ServerValue>,
    },
    StepEnd {
        affected_row_count: u64,
    },
    StepError {
        error: ServerError,
    },
    Error {
        error: ServerError,
    },
    #[serde(other)]
    Other,
}

#[derive(Deserialize)]
struct ServerColumn {
    name: Option<String>,
    decltype: Option<String>,
}

#[derive(Deserialize)]
struct ServerError {
    message: String,
    code: Option<String>,
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum ServerValue {
    Null,
    Integer { value: String },
    Float { value: Option<f64> },
    Text { value: String },
    Blob { base64: String },
}

impl From<ServerError> for Error {
    fn from(ServerError { message, code }: ServerError) -> Self {
        Self::Server {
            code,
            message,
            line: None,
        }
    }
}

fn unexpected() -> Error {
    Error::Connection("the server did not answer like a libSQL server".into())
}

impl ServerValue {
    fn read(self) -> Result<Value> {
        Ok(match self {
            Self::Null => Value::Null,
            Self::Integer { value } => Value::Integer(value.parse().map_err(|_| unexpected())?),
            // An infinity, whose sign is lost.
            Self::Float { value } => Value::Real(value.unwrap_or(f64::NAN)),
            Self::Text { value } => Value::Text(value),
            Self::Blob { base64 } => {
                // Padded or not, depending on the server.
                let digits = base64.trim_end_matches('=');
                let bytes = base64::engine::general_purpose::STANDARD_NO_PAD.decode(digits);
                Value::Blob(bytes.map_err(|_| unexpected())?)
            }
        })
    }
}

fn argument(value: Value) -> Result<Json> {
    Ok(match value {
        Value::Null => json!({ "type": "null" }),
        Value::Integer(number) => json!({ "type": "integer", "value": number.to_string() }),
        Value::Real(number) if !number.is_finite() => {
            return Err(Error::Unsupported(
                "the protocol of libSQL cannot carry an infinite number".into(),
            ));
        }
        Value::Real(number) => json!({ "type": "float", "value": number }),
        Value::Text(text) => json!({ "type": "text", "value": text }),
        Value::Blob(bytes) => json!({ "type": "blob", "base64": BASE64.encode(bytes) }),
    })
}

impl Answer {
    async fn line<'a, T: Deserialize<'a>>(&'a mut self) -> Result<Option<T>> {
        let mut searched = self.at;
        let end = loop {
            if let Some(end) = self.read[searched..].iter().position(|b| *b == b'\n') {
                break searched + end;
            }
            self.read.drain(..self.at);
            self.at = 0;
            searched = self.read.len();
            match self.body.frame().await {
                Some(frame) => {
                    if let Ok(data) = frame.map_err(connection_error)?.into_data() {
                        self.read.extend_from_slice(&data);
                    }
                }
                None if self.read.is_empty() => return Ok(None),
                None => break self.read.len(),
            }
        };
        let line = &self.read[self.at..end];
        self.at = (end + 1).min(self.read.len());
        serde_json::from_slice(line)
            .map(Some)
            .map_err(|_| unexpected())
    }
}

/// What a page of error may hold at most.
const MAX_ERROR_BYTES: usize = 1 << 16;

impl ServerConnection {
    fn request(&self, path: &str, body: &Json) -> Result<Request<Full<Bytes>>> {
        let mut request = Request::post(path).header(HOST, &self.host);
        if let Some(authorization) = &self.authorization {
            request = request.header(AUTHORIZATION, authorization);
        }
        let body = Full::from(body.to_string());
        request.body(body).map_err(connection_error)
    }

    async fn run(&mut self, sql: &str, params: Vec<Value>) -> Result<Vec<Column>> {
        let args = params
            .into_iter()
            .map(argument)
            .collect::<Result<Vec<_>>>()?;
        let steps = json!([{ "stmt": { "sql": sql, "args": args } }]);
        let body = json!({ "baton": self.baton.take(), "batch": { "steps": steps } });
        let request = self.request("/v3/cursor", &body)?;
        let sender = self.sender.as_mut().ok_or_else(unexpected)?;
        sender.ready().await.map_err(connection_error)?;
        let response = sender.send_request(request).await;
        let (head, body) = response.map_err(connection_error)?.into_parts();
        if head.status != StatusCode::OK {
            return Err(refusal(head.status, body).await);
        }
        let mut answer = Answer {
            body,
            read: vec![],
            at: 0,
        };
        let opened: Opened = answer.line().await?.ok_or_else(unexpected)?;
        if opened.base_url.is_some() {
            // Going there would send the token to an address the user did not choose.
            return Err(Error::Unsupported(
                "this server sends its clients to another address, which Rowdeo does not follow"
                    .into(),
            ));
        }
        self.baton = opened.baton;
        let answer = self.answer.insert(answer);
        loop {
            match answer.line().await?.ok_or_else(unexpected)? {
                Entry::StepBegin { cols } => {
                    self.returns_rows = !cols.is_empty();
                    let columns = cols.into_iter().map(|column| Column {
                        name: column.name.unwrap_or_default(),
                        type_name: type_name(column.decltype.as_deref()),
                    });
                    return Ok(columns.collect());
                }
                Entry::StepError { error } | Entry::Error { error } => {
                    self.finish().await?;
                    return Err(error.into());
                }
                _ => {}
            }
        }
    }

    /// The next row, or at the end the number of rows written.
    async fn next_row(&mut self) -> Result<Result<Vec<Value>, u64>> {
        let Some(answer) = &mut self.answer else {
            return Err(Error::Unsupported("no statement is running".into()));
        };
        loop {
            match answer.line().await?.ok_or_else(unexpected)? {
                Entry::Row { row } => {
                    let values = row.into_iter().map(ServerValue::read);
                    return Ok(Ok(values.collect::<Result<_>>()?));
                }
                Entry::StepEnd { affected_row_count } => {
                    self.finish().await?;
                    return Ok(Err(affected_row_count));
                }
                Entry::StepError { error } | Entry::Error { error } => {
                    self.finish().await?;
                    return Err(error.into());
                }
                _ => {}
            }
        }
    }

    /// The next request can only go once the whole answer was read.
    async fn finish(&mut self) -> Result<()> {
        if let Some(mut answer) = self.answer.take() {
            while answer.line::<Entry>().await?.is_some() {}
        }
        Ok(())
    }
}

async fn refusal(status: StatusCode, body: Incoming) -> Error {
    let body = Limited::new(body, MAX_ERROR_BYTES).collect().await;
    let body: Option<Json> = body
        .ok()
        .and_then(|body| serde_json::from_slice(&body.to_bytes()).ok());
    let said = body.as_ref().and_then(|body| {
        let text = body.get("message").or_else(|| body.get("error"))?;
        text.as_str()
    });
    let message = match said {
        Some(said) => said.to_owned(),
        None if status == StatusCode::NOT_FOUND => {
            "there is no libSQL server at this address".into()
        }
        None => format!("the server answered: {status}"),
    };
    Error::Server {
        code: Some(status.as_u16().to_string()),
        message,
        line: None,
    }
}

#[async_trait]
impl Execution for ServerConnection {
    fn canceller(&self) -> Arc<dyn Canceller> {
        Arc::new(Stop(self.socket.clone()))
    }

    async fn start(&mut self, statement: &str) -> Result<Vec<Column>> {
        self.run(statement, vec![]).await
    }

    async fn start_with(&mut self, statement: &str, values: &Values) -> Result<Vec<Column>> {
        let (sql, values) = value::bound(statement, values, value::numbered)?;
        self.run(&sql, values).await
    }

    async fn next_batch(&mut self, max_rows: usize) -> Result<Batch> {
        let mut batch = Batch::default();
        while !batch.is_full(max_rows) {
            match self.next_row().await? {
                Ok(row) => batch.push(row.iter().map(value::text).collect()),
                Err(affected) => {
                    batch.affected = (!self.returns_rows).then_some(affected);
                    batch.done = true;
                    break;
                }
            }
        }
        Ok(batch)
    }
}

#[async_trait]
impl Connection for ServerConnection {
    async fn query(&mut self, sql: &str, params: Vec<Value>) -> Result<Vec<Vec<Value>>> {
        self.run(sql, params).await?;
        let mut rows = vec![];
        while let Ok(row) = self.next_row().await? {
            rows.push(row);
        }
        Ok(rows)
    }
}

/// The protocol has no message to cancel: the server stops when the connection closes.
struct Stop(Arc<Socket>);

#[async_trait]
impl Canceller for Stop {
    async fn cancel(&self) -> Result<()> {
        // An error means that it is closed already.
        self.0.shutdown(Shutdown::Both).ok();
        Ok(())
    }
}
