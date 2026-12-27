//! The client side of the MySQL protocol, as far as Rowdeo needs it. The existing clients trust
//! their own list of certificates instead of the system's, and always let the server run several
//! statements at once and ask for local files. This one never offers either.

use std::sync::Arc;

use aws_lc_rs::{
    digest::{self, SHA1_FOR_LEGACY_USE_ONLY, SHA256},
    rsa::{OAEP_SHA1_MGF1SHA1, OaepPublicEncryptingKey, PublicEncryptingKey},
};
use rowdeo_core::{Cell, ConnectConfig, Error, Result, number_after};
use rustls::pki_types::{ServerName, SubjectPublicKeyInfoDer, pem::PemObject};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader},
    net::TcpStream,
};
use tokio_rustls::TlsConnector;

use crate::cell::{self, Definition};

const LONG_PASSWORD: u32 = 1;
/// An update counts the rows it found, not only those it made different.
const FOUND_ROWS: u32 = 1 << 1;
const LONG_FLAG: u32 = 1 << 2;
const CONNECT_WITH_DB: u32 = 1 << 3;
const PROTOCOL_41: u32 = 1 << 9;
const SSL: u32 = 1 << 11;
const TRANSACTIONS: u32 = 1 << 13;
const SECURE_CONNECTION: u32 = 1 << 15;
/// For the results of procedures. Nothing to do with several statements in one text.
const MULTI_RESULTS: u32 = 1 << 17;
const PS_MULTI_RESULTS: u32 = 1 << 18;
const PLUGIN_AUTH: u32 = 1 << 19;

const UTF8MB4: u8 = 45;
/// Longer messages are cut into packets of this size.
const MAX_PACKET: usize = 0xff_ffff;
/// Status flag: another result follows.
const MORE_RESULTS: u16 = 8;
const IN_TRANSACTION: u16 = 1;

const QUERY: u8 = 0x03;
const PREPARE: u8 = 0x16;
const EXECUTE: u8 = 0x17;
const CLOSE_STATEMENT: u8 = 0x19;

const NOT_PREPARABLE: &str = "1295";

trait Stream: AsyncRead + AsyncWrite + Send + Sync + Unpin {}
impl<T: AsyncRead + AsyncWrite + Send + Sync + Unpin> Stream for T {}

pub type Tls = (TlsConnector, ServerName<'static>);

/// How statements without values are sent. A prepared one is the safest: only one runs, whatever
/// the text holds, and MySQL only sends all the digits of a FLOAT that way.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Protocol {
    Prepared,
    /// Some cannot be prepared.
    PreparedOrText,
    /// Doris and StarRocks answer to a prepared EXPLAIN with something else than its result.
    Text,
}

pub struct Client {
    stream: BufReader<Box<dyn Stream>>,
    encrypted: bool,
    sequence: u8,
    /// What the server calls this connection.
    pub id: u32,
    /// The result being read.
    result: Option<Rows>,
    /// Closed before the next command: by then its rows were read.
    prepared: Option<u32>,
    /// An exchange was left halfway: what comes next on the stream is unknown.
    busy: bool,
    /// At the end of the last statement that went well.
    in_transaction: bool,
    pub protocol: Protocol,
}

#[derive(Clone)]
struct Rows {
    columns: Arc<[Definition]>,
    binary: bool,
}

/// The start of a result.
pub enum Reply {
    Rows(Arc<[Definition]>),
    Done(Done),
}

#[derive(Debug, Clone, Copy, Default)]
pub struct Done {
    pub affected: u64,
    pub more: bool,
}

impl Client {
    pub async fn connect(
        config: &ConnectConfig,
        database: Option<&str>,
        tls: Option<&Tls>,
    ) -> Result<Self> {
        let stream = TcpStream::connect((&*config.host, config.port)).await;
        let stream = stream
            .map_err(|error| Error::Connection(format!("error connecting to server: {error}")))?;
        stream.set_nodelay(true).map_err(lost)?;
        let mut client = Self {
            stream: BufReader::new(Box::new(stream)),
            encrypted: false,
            sequence: 0,
            id: 0,
            result: None,
            prepared: None,
            busy: false,
            in_transaction: false,
            protocol: Protocol::PreparedOrText,
        };
        client.log_in(config, database, tls).await?;
        Ok(client)
    }

    async fn log_in(
        &mut self,
        config: &ConnectConfig,
        database: Option<&str>,
        tls: Option<&Tls>,
    ) -> Result<()> {
        let greeting = self.read_packet().await?;
        let greeting = Greeting::parse(&greeting)?;
        self.id = greeting.id;
        let mut flags = LONG_PASSWORD
            | FOUND_ROWS
            | LONG_FLAG
            | PROTOCOL_41
            | TRANSACTIONS
            | SECURE_CONNECTION
            | MULTI_RESULTS
            | PS_MULTI_RESULTS
            | PLUGIN_AUTH;
        if database.is_some() {
            flags |= CONNECT_WITH_DB;
        }
        if tls.is_some() {
            // Never a plaintext connection instead.
            if greeting.flags & SSL == 0 {
                return Err(Error::Connection("the server does not support TLS".into()));
            }
            flags |= SSL;
        }
        flags &= greeting.flags | CONNECT_WITH_DB;

        let mut hello = flags.to_le_bytes().to_vec();
        hello.extend((MAX_PACKET as u32).to_le_bytes());
        hello.push(UTF8MB4);
        hello.extend([0; 23]);
        if let Some((tls, host)) = tls {
            self.write_packet(&hello).await?;
            // Whatever came in plaintext after the greeting must not pass for encrypted.
            if !self.stream.buffer().is_empty() {
                return Err(unexpected());
            }
            let plain = std::mem::replace(
                &mut self.stream,
                BufReader::new(Box::new(tokio::io::empty())),
            );
            let secure = tls.connect(host.clone(), plain.into_inner()).await;
            let secure = secure.map_err(|error| {
                Error::Connection(format!("error performing TLS handshake: {error}"))
            })?;
            self.stream = BufReader::new(Box::new(secure));
            self.encrypted = true;
        }

        let password = config.password.expose().as_bytes();
        let (mut plugin, mut nonce) = (greeting.plugin, greeting.nonce);
        // A server may start with a method this user does not have, then ask for the right one.
        let proof = self.proof(&plugin, password, &nonce).unwrap_or_default();
        hello.extend(config.user.as_bytes());
        hello.push(0);
        hello.push(proof.len() as u8);
        hello.extend(proof);
        if let Some(database) = database {
            hello.extend(database.as_bytes());
            hello.push(0);
        }
        hello.extend(plugin.as_bytes());
        hello.push(0);
        self.write_packet(&hello).await?;

        loop {
            let packet = self.read_packet().await?;
            match packet[..] {
                [0, ..] => return Ok(()),
                [0xff, ..] => return Err(server_error(&packet)),
                [0xfe, ref rest @ ..] => {
                    let mut rest = Reader(rest);
                    plugin = rest.text_until_zero()?;
                    nonce = rest.0.strip_suffix(&[0]).unwrap_or(rest.0).to_vec();
                    let proof = self.proof(&plugin, password, &nonce)?;
                    self.write_packet(&proof).await?;
                }
                // The server remembers this password: the proof was enough.
                [1, 3] => {}
                // It does not, and needs the password itself.
                [1, 4] if plugin == "caching_sha2_password" => {
                    let mut password = [password, &[0]].concat();
                    if !self.encrypted {
                        self.write_packet(&[2]).await?;
                        let key = self.read_packet().await?;
                        password = encrypt(password, &nonce, key.get(1..).unwrap_or_default())?;
                    }
                    self.write_packet(&password).await?;
                }
                _ => return Err(unexpected()),
            }
        }
    }

    /// What proves to the server that the user knows the password.
    fn proof(&self, plugin: &str, password: &[u8], nonce: &[u8]) -> Result<Vec<u8>> {
        let hash = |algorithm, parts: &[&[u8]]| {
            let hash = digest::digest(algorithm, &parts.concat());
            hash.as_ref().to_vec()
        };
        let xor = |a: Vec<u8>, b: Vec<u8>| a.iter().zip(b).map(|(a, b)| a ^ b).collect();
        match plugin {
            "mysql_native_password" | "caching_sha2_password" if password.is_empty() => Ok(vec![]),
            "mysql_native_password" => {
                let algorithm = &SHA1_FOR_LEGACY_USE_ONLY;
                let once = hash(algorithm, &[password]);
                let twice = hash(algorithm, &[&once]);
                Ok(xor(once, hash(algorithm, &[nonce, &twice])))
            }
            "caching_sha2_password" => {
                let once = hash(&SHA256, &[password]);
                let twice = hash(&SHA256, &[&once]);
                Ok(xor(once, hash(&SHA256, &[&twice, nonce])))
            }
            "mysql_clear_password" if self.encrypted => Ok([password, &[0]].concat()),
            "mysql_clear_password" => Err(Error::Connection(
                "this user's password can only be sent over TLS: turn encryption on".into(),
            )),
            _ => Err(Error::Unsupported(format!(
                "this user signs in with \"{plugin}\", which Rowdeo does not know yet"
            ))),
        }
    }

    pub fn is_usable(&self) -> bool {
        !self.busy
    }

    /// Asks the server: an error does not say it.
    pub async fn in_transaction(&mut self) -> Result<bool> {
        self.run("SELECT 1", &[]).await?;
        Ok(self.in_transaction)
    }

    /// Starts one statement. MySQL refuses a text that holds several; Doris and StarRocks run them
    /// all, unless they are prepared.
    pub async fn start(&mut self, sql: &str) -> Result<Reply> {
        if self.protocol == Protocol::Text {
            return self.start_text(sql).await;
        }
        let reply = match self.prepare(sql).await {
            Ok(0) => self.execute(&[]).await,
            Ok(_) => Err(Error::Unsupported(
                "Rowdeo has no value to give to ?".into(),
            )),
            Err(error) => Err(error),
        };
        match reply {
            // SingleStore only says so once it should run: either way, nothing ran.
            Err(Error::Server { code, .. })
                if code.as_deref() == Some(NOT_PREPARABLE)
                    && self.protocol == Protocol::PreparedOrText =>
            {
                self.start_text(sql).await
            }
            reply => reply,
        }
    }

    /// Nothing here checks that there is only one statement.
    pub async fn start_text(&mut self, sql: &str) -> Result<Reply> {
        self.command(QUERY, sql.as_bytes()).await?;
        self.read_reply(false).await
    }

    /// The same with values, bound to the `?`.
    pub async fn start_with(&mut self, sql: &str, values: &[Cell]) -> Result<Reply> {
        if usize::from(self.prepare(sql).await?) != values.len() {
            return Err(Error::Unsupported("a value is missing".into()));
        }
        self.execute(values).await
    }

    /// Runs an internal statement to its end.
    pub async fn run(&mut self, sql: &str, values: &[Cell]) -> Result<(Vec<Vec<Cell>>, Done)> {
        let reply = if values.is_empty() {
            self.start(sql).await?
        } else {
            self.start_with(sql, values).await?
        };
        let mut rows = vec![];
        let done = match reply {
            Reply::Done(done) => done,
            Reply::Rows(_) => loop {
                match self.next_row().await? {
                    Ok(row) => rows.push(row),
                    Err(done) => break done,
                }
            },
        };
        Ok((rows, done))
    }

    /// Gets a statement ready for `execute`. Returns its number of `?`.
    async fn prepare(&mut self, sql: &str) -> Result<u16> {
        self.command(PREPARE, sql.as_bytes()).await?;
        let packet = self.read_packet().await?;
        if packet.first() == Some(&0xff) {
            self.busy = false;
            return Err(server_error(&packet));
        }
        let mut reader = Reader(&packet);
        reader.take(1)?;
        let (statement, columns, parameters) = (reader.u32()?, reader.u16()?, reader.u16()?);
        for count in [parameters, columns] {
            if count > 0 {
                // The definitions, then the packet that ends them.
                for _ in 0..=count {
                    self.read_packet().await?;
                }
            }
        }
        self.busy = false;
        self.prepared = Some(statement);
        Ok(parameters)
    }

    async fn execute(&mut self, values: &[Cell]) -> Result<Reply> {
        let Some(statement) = self.prepared.take() else {
            return Err(Error::Unsupported("no statement is ready".into()));
        };
        let mut body = statement.to_le_bytes().to_vec();
        // No cursor: the server sends the rows as it finds them.
        body.push(0);
        body.extend(1u32.to_le_bytes());
        if !values.is_empty() {
            let mut nulls = vec![0; values.len().div_ceil(8)];
            for (i, value) in values.iter().enumerate() {
                nulls[i / 8] |= u8::from(value.is_none()) << (i % 8);
            }
            body.extend(nulls);
            body.push(1);
            // All as text: the server converts it to the type of the column.
            body.extend([cell::VAR_STRING, 0].repeat(values.len()));
            for value in values.iter().flatten() {
                write_length(&mut body, value.len());
                body.extend(value.as_bytes());
            }
        }
        self.command(EXECUTE, &body).await?;
        self.prepared = Some(statement);
        self.read_reply(true).await
    }

    async fn read_reply(&mut self, binary: bool) -> Result<Reply> {
        let packet = self.read_packet().await?;
        match packet.first() {
            Some(0) => {
                let mut reader = Reader(&packet[1..]);
                let (affected, _) = (reader.length()?, reader.length()?);
                let status = reader.u16()?;
                let more = status & MORE_RESULTS != 0;
                self.in_transaction = status & IN_TRANSACTION != 0;
                self.busy = more;
                Ok(Reply::Done(Done { affected, more }))
            }
            Some(0xff) => {
                self.busy = false;
                Err(server_error(&packet))
            }
            // The server asks for a file of this computer, though it was told not to.
            Some(0xfb) | None => Err(unexpected()),
            Some(_) => {
                let count = Reader(&packet).length()?;
                let mut columns = vec![];
                for _ in 0..count {
                    columns.push(Definition::parse(&self.read_packet().await?)?);
                }
                self.read_packet().await?;
                let columns: Arc<[_]> = columns.into();
                self.result = Some(Rows {
                    columns: columns.clone(),
                    binary,
                });
                Ok(Reply::Rows(columns))
            }
        }
    }

    /// The next row, or how the result ended.
    pub async fn next_row(&mut self) -> Result<Result<Vec<Cell>, Done>> {
        let Some(Rows { columns, binary }) = self.result.clone() else {
            return Err(Error::Unsupported("no statement is running".into()));
        };
        match self.next_packet().await? {
            Ok(packet) => cell::row(&packet, &columns, binary).map(Ok),
            Err(done) => Ok(Err(done)),
        }
    }

    async fn next_packet(&mut self) -> Result<Result<Vec<u8>, Done>> {
        let packet = self.read_packet().await?;
        match packet.first() {
            Some(0xff) => {
                (self.result, self.busy) = (None, false);
                Err(server_error(&packet))
            }
            Some(0xfe) if packet.len() < 9 => {
                let mut reader = Reader(&packet[1..]);
                reader.u16()?;
                let status = reader.u16()?;
                let more = status & MORE_RESULTS != 0;
                self.in_transaction = status & IN_TRANSACTION != 0;
                (self.result, self.busy) = (None, more);
                Ok(Err(Done { affected: 0, more }))
            }
            _ => Ok(Ok(packet)),
        }
    }

    /// Reads the results that follow the first one. Whether any of them had rows.
    pub async fn skip_results(&mut self, mut done: Done) -> Result<bool> {
        let mut rows = false;
        while done.more {
            done = match self.read_reply(false).await? {
                Reply::Done(done) => done,
                Reply::Rows(_) => {
                    rows = true;
                    loop {
                        if let Err(done) = self.next_packet().await? {
                            break done;
                        }
                    }
                }
            };
        }
        Ok(rows)
    }

    async fn command(&mut self, command: u8, body: &[u8]) -> Result<()> {
        if self.busy {
            return Err(Error::Unsupported(
                "the previous statement is not done".into(),
            ));
        }
        self.busy = true;
        if let Some(statement) = self.prepared.take() {
            // The server does not answer this one.
            self.sequence = 0;
            let close = [&[CLOSE_STATEMENT], &statement.to_le_bytes()[..]].concat();
            self.write_packet(&close).await?;
        }
        self.sequence = 0;
        self.write_packet(&[&[command], body].concat()).await
    }

    async fn write_packet(&mut self, body: &[u8]) -> Result<()> {
        let mut rest = body;
        loop {
            let (part, after) = rest.split_at(rest.len().min(MAX_PACKET));
            let header = (part.len() as u32) | u32::from(self.sequence) << 24;
            self.sequence = self.sequence.wrapping_add(1);
            let packet = [&header.to_le_bytes(), part].concat();
            self.stream.write_all(&packet).await.map_err(lost)?;
            rest = after;
            // A full packet says that another one follows, even an empty one.
            if part.len() < MAX_PACKET {
                break;
            }
        }
        self.stream.flush().await.map_err(lost)
    }

    async fn read_packet(&mut self) -> Result<Vec<u8>> {
        let mut packet = vec![];
        loop {
            let header = self.stream.read_u32_le().await.map_err(lost)?;
            let length = header as usize & MAX_PACKET;
            if (header >> 24) as u8 != self.sequence {
                return Err(unexpected());
            }
            self.sequence = self.sequence.wrapping_add(1);
            let start = packet.len();
            packet.resize(start + length, 0);
            let part = &mut packet[start..];
            self.stream.read_exact(part).await.map_err(lost)?;
            if length < MAX_PACKET {
                return Ok(packet);
            }
        }
    }
}

/// The first message of the server.
struct Greeting {
    id: u32,
    flags: u32,
    nonce: Vec<u8>,
    plugin: String,
}

impl Greeting {
    fn parse(packet: &[u8]) -> Result<Self> {
        let mut reader = Reader(packet);
        match reader.take(1)? {
            [10] => {}
            // Too many connections, or this computer is blocked.
            [0xff] => return Err(server_error(packet)),
            _ => return Err(Error::Connection("this is not a MySQL server".into())),
        }
        reader.text_until_zero()?;
        let id = reader.u32()?;
        let mut nonce = reader.take(8)?.to_vec();
        reader.take(1)?;
        let low = reader.u16()?;
        reader.take(3)?;
        let flags = u32::from(low) | u32::from(reader.u16()?) << 16;
        let length = usize::from(reader.take(1)?[0]);
        reader.take(10)?;
        let rest = reader.take(length.saturating_sub(8).max(13))?;
        nonce.extend(rest.strip_suffix(&[0]).unwrap_or(rest));
        let plugin = if flags & PLUGIN_AUTH == 0 {
            "mysql_native_password".into()
        } else {
            reader.text_until_zero()?
        };
        Ok(Self {
            id,
            flags,
            nonce,
            plugin,
        })
    }
}

/// Without TLS, the password is hidden with a key that the server gives.
fn encrypt(mut password: Vec<u8>, nonce: &[u8], key: &[u8]) -> Result<Vec<u8>> {
    if nonce.is_empty() {
        return Err(unexpected());
    }
    for (byte, mask) in password.iter_mut().zip(nonce.iter().cycle()) {
        *byte ^= mask;
    }
    let refused = |_| Error::Connection("the server sent a key that is not valid".into());
    let key = SubjectPublicKeyInfoDer::from_pem_slice(key).map_err(|_| unexpected())?;
    let key = PublicEncryptingKey::from_der(&key).map_err(|_| unexpected())?;
    let key = OaepPublicEncryptingKey::new(key).map_err(refused)?;
    let mut encrypted = vec![0; key.ciphertext_size()];
    key.encrypt(&OAEP_SHA1_MGF1SHA1, &password, &mut encrypted, None)
        .map_err(refused)?;
    Ok(encrypted)
}

fn server_error(packet: &[u8]) -> Error {
    let mut reader = Reader(packet.get(1..).unwrap_or_default());
    let code = reader.u16().unwrap_or_default();
    // The SQLSTATE says less than the code.
    let message = match reader.0 {
        [b'#', _, _, _, _, _, message @ ..] => message,
        message => message,
    };
    let message = String::from_utf8_lossy(message).into_owned();
    Error::Server {
        code: Some(code.to_string()),
        // Only for a mistake in the syntax.
        line: number_after(&message, " at line ")
            // TiDB.
            .or_else(|| number_after(&message, " to use line ")),
        message,
    }
}

fn lost(error: std::io::Error) -> Error {
    Error::Connection(format!("the connection to the server was lost: {error}"))
}

pub fn unexpected() -> Error {
    Error::Connection("the server sent something unexpected".into())
}

fn write_length(out: &mut Vec<u8>, length: usize) {
    let bytes = (length as u64).to_le_bytes();
    match length {
        0..=250 => out.push(bytes[0]),
        251..=0xffff => {
            out.push(0xfc);
            out.extend(&bytes[..2]);
        }
        0x1_0000..=0xff_ffff => {
            out.push(0xfd);
            out.extend(&bytes[..3]);
        }
        _ => {
            out.push(0xfe);
            out.extend(bytes);
        }
    }
}

/// Reads what the server sent, which may be shorter than it says.
pub struct Reader<'a>(pub &'a [u8]);

impl<'a> Reader<'a> {
    pub fn take(&mut self, length: usize) -> Result<&'a [u8]> {
        let (taken, rest) = self.0.split_at_checked(length).ok_or_else(unexpected)?;
        self.0 = rest;
        Ok(taken)
    }

    pub fn array<const N: usize>(&mut self) -> Result<[u8; N]> {
        self.take(N)?.try_into().map_err(|_| unexpected())
    }

    pub fn u16(&mut self) -> Result<u16> {
        Ok(u16::from_le_bytes(self.array()?))
    }

    pub fn u32(&mut self) -> Result<u32> {
        Ok(u32::from_le_bytes(self.array()?))
    }

    /// A number whose size depends on its first byte.
    pub fn length(&mut self) -> Result<u64> {
        let size = match self.take(1)?[0] {
            small @ 0..=250 => return Ok(small.into()),
            0xfc => 2,
            0xfd => 3,
            0xfe => 8,
            _ => return Err(unexpected()),
        };
        let mut bytes = [0; 8];
        bytes[..size].copy_from_slice(self.take(size)?);
        Ok(u64::from_le_bytes(bytes))
    }

    pub fn bytes(&mut self) -> Result<&'a [u8]> {
        let length = self.length()?.try_into().map_err(|_| unexpected())?;
        self.take(length)
    }

    fn text_until_zero(&mut self) -> Result<String> {
        let end = self.0.iter().position(|byte| *byte == 0);
        // Some servers leave out the last one.
        let text = self.take(end.unwrap_or(self.0.len()))?;
        if end.is_some() {
            self.take(1)?;
        }
        Ok(String::from_utf8_lossy(text).into_owned())
    }
}

#[cfg(test)]
mod mysql {
    use rowdeo_core::Secret;
    use rustls::{
        ClientConfig, DigitallySignedStruct, SignatureScheme,
        client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier},
        crypto::aws_lc_rs::default_provider,
        pki_types::{CertificateDer, UnixTime},
    };

    use super::*;

    /// The certificate of the test server is signed by nobody. Only here is that accepted.
    #[derive(Debug)]
    struct Anyone;

    impl ServerCertVerifier for Anyone {
        fn verify_server_cert(
            &self,
            _: &CertificateDer<'_>,
            _: &[CertificateDer<'_>],
            _: &ServerName<'_>,
            _: &[u8],
            _: UnixTime,
        ) -> Result<ServerCertVerified, rustls::Error> {
            Ok(ServerCertVerified::assertion())
        }

        fn verify_tls12_signature(
            &self,
            _: &[u8],
            _: &CertificateDer<'_>,
            _: &DigitallySignedStruct,
        ) -> Result<HandshakeSignatureValid, rustls::Error> {
            Ok(HandshakeSignatureValid::assertion())
        }

        fn verify_tls13_signature(
            &self,
            _: &[u8],
            _: &CertificateDer<'_>,
            _: &DigitallySignedStruct,
        ) -> Result<HandshakeSignatureValid, rustls::Error> {
            Ok(HandshakeSignatureValid::assertion())
        }

        fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
            let algorithms = default_provider().signature_verification_algorithms;
            algorithms.supported_schemes()
        }
    }

    #[tokio::test]
    async fn signs_in_over_tls() {
        let tls = ClientConfig::builder_with_provider(Arc::new(default_provider()))
            .with_safe_default_protocol_versions()
            .unwrap()
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(Anyone))
            .with_no_client_auth();
        let tls = (
            TlsConnector::from(Arc::new(tls)),
            ServerName::try_from("localhost").unwrap(),
        );
        let mut config: ConnectConfig = serde_json::from_str(
            r#"{ "host": "127.0.0.1", "port": 55500, "user": "rowdeo", "password": "rowdeo_dev" }"#,
        )
        .unwrap();
        let connected = Client::connect(&config, None, Some(&tls)).await;
        let mut client = connected.expect("start the server mysql of testdata/mysql first");
        // Makes the server ask for the password itself at the next connection.
        for sql in ["FLUSH PRIVILEGES", "SHOW STATUS LIKE 'Ssl_cipher'"] {
            let (rows, _) = client.run(sql, &[]).await.unwrap();
            assert!(rows.iter().all(|row| row[1].as_deref() != Some("")));
        }
        Client::connect(&config, None, Some(&tls)).await.unwrap();
        config.password = Secret::new("wrong");
        assert!(Client::connect(&config, None, Some(&tls)).await.is_err());
        // The same without TLS, where the password is hidden with the key of the server.
        config.password = Secret::new("rowdeo_dev");
        client.run("FLUSH PRIVILEGES", &[]).await.unwrap();
        Client::connect(&config, None, None).await.unwrap();
    }
}
