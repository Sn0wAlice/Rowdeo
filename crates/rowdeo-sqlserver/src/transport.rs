//! Packets of TDS, and the start of a connection up to TLS.

use std::{
    io,
    pin::Pin,
    sync::Arc,
    task::{Context, Poll, ready},
};

use rowdeo_core::{Error, Result, Tls};
use rustls::{
    ClientConfig, DigitallySignedStruct, SignatureScheme,
    client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier},
    crypto::{CryptoProvider, aws_lc_rs},
    pki_types::{CertificateDer, ServerName, UnixTime},
};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, ReadBuf},
    net::TcpStream,
};
use tokio_rustls::TlsConnector;

use crate::client::{lost, unexpected};

const PRELOGIN: u8 = 0x12;
const LOGIN: u8 = 0x10;
/// The last packet of a message.
const LAST: u8 = 1;
const HEADER: usize = 8;
/// Of a packet, header included, until the server agrees to another size.
pub const FIRST_SIZE: usize = 4096;

/// What the pre-login says of encryption.
const LOGIN_ONLY: u8 = 0;
const ALWAYS: u8 = 1;
const REQUIRED: u8 = 3;

pub trait Stream: AsyncRead + AsyncWrite + Send + Sync + Unpin {}
impl<T: AsyncRead + AsyncWrite + Send + Sync + Unpin> Stream for T {}

pub async fn write_message(
    stream: &mut (impl AsyncWrite + Unpin),
    kind: u8,
    body: &[u8],
    size: usize,
) -> Result<()> {
    let mut parts = body.chunks(size - HEADER).peekable();
    let mut number = 1u8;
    // An attention has no body.
    let mut part = parts.next().unwrap_or_default();
    loop {
        let next = parts.next();
        let status = if next.is_none() { LAST } else { 0 };
        let length = (HEADER + part.len()) as u16;
        let [high, low] = length.to_be_bytes();
        let header = [kind, status, high, low, 0, 0, number, 0];
        let packet = [&header, part].concat();
        stream.write_all(&packet).await.map_err(lost)?;
        number = number.wrapping_add(1);
        match next {
            Some(next) => part = next,
            None => break,
        }
    }
    stream.flush().await.map_err(lost)
}

/// Adds the content of the next packet to `out`. Whether it is the last one of the message.
pub async fn read_packet(stream: &mut (impl AsyncRead + Unpin), out: &mut Vec<u8>) -> Result<bool> {
    let mut header = [0; HEADER];
    stream.read_exact(&mut header).await.map_err(lost)?;
    let length = usize::from(u16::from_be_bytes([header[2], header[3]]));
    let start = out.len();
    out.resize(
        start + length.checked_sub(HEADER).ok_or_else(unexpected)?,
        0,
    );
    let content = &mut out[start..];
    stream.read_exact(content).await.map_err(lost)?;
    Ok(header[1] & LAST != 0)
}

/// How to reach the server, from the settings of the user.
pub struct Security {
    tls: Tls,
    connector: TlsConnector,
    host: ServerName<'static>,
}

impl Security {
    pub fn new(tls: Tls, host: &str) -> Result<Self> {
        let config = match tls {
            Tls::Verify => rowdeo_core::tls_config()?,
            Tls::Disable => login_only()?,
        };
        Ok(Self {
            tls,
            connector: Arc::new(config).into(),
            host: ServerName::try_from(host.to_owned())
                .map_err(|_| Error::Connection("this host name is not valid".into()))?,
        })
    }

    /// Sends `login`, which holds the password: never in plain text. Without encryption, SQL Server
    /// still encrypts this message, and nothing after it.
    pub async fn connect(&self, tcp: TcpStream, login: &[u8]) -> Result<Box<dyn Stream>> {
        let mut tunnel = Tunnel::new(tcp);
        let wanted = match self.tls {
            Tls::Verify => ALWAYS,
            Tls::Disable => LOGIN_ONLY,
        };
        match (self.tls, prelogin(&mut tunnel.tcp, wanted).await?) {
            (Tls::Verify, ALWAYS | REQUIRED) | (Tls::Disable, LOGIN_ONLY) => {}
            (Tls::Verify, _) => {
                return Err(Error::Connection("the server does not support TLS".into()));
            }
            (Tls::Disable, ALWAYS | REQUIRED) => {
                return Err(Error::Connection(
                    "the server only accepts encrypted connections: turn encryption on".into(),
                ));
            }
            (Tls::Disable, _) => {
                return Err(Error::Connection(
                    "the server cannot encrypt the password: Rowdeo does not send it".into(),
                ));
            }
        }
        let connected = self.connector.connect(self.host.clone(), tunnel).await;
        let mut stream = connected.map_err(|error| {
            Error::Connection(format!("error performing TLS handshake: {error}"))
        })?;
        stream.get_mut().0.wrapping = false;
        write_message(&mut stream, LOGIN, login, FIRST_SIZE).await?;
        Ok(match self.tls {
            Tls::Verify => Box::new(stream),
            Tls::Disable => Box::new(stream.into_inner().0),
        })
    }
}

/// Returns what the server says of encryption.
async fn prelogin(tcp: &mut TcpStream, encryption: u8) -> Result<u8> {
    const VERSION: u8 = 0;
    const ENCRYPTION: u8 = 1;
    const END: u8 = 0xff;
    // The options with their place and their length, then what they hold.
    let message = [
        &[VERSION, 0, 11, 0, 6, ENCRYPTION, 0, 17, 0, 1, END][..],
        &[0, 0, 0, 0, 0, 0, encryption],
    ];
    write_message(tcp, PRELOGIN, &message.concat(), FIRST_SIZE).await?;
    let mut answer = vec![];
    while !read_packet(tcp, &mut answer).await? {}
    for option in answer.as_chunks::<5>().0 {
        match option {
            [ENCRYPTION, high, low, _, _] => {
                let place = usize::from(u16::from_be_bytes([*high, *low]));
                return answer.get(place).copied().ok_or_else(unexpected);
            }
            [END, ..] => break,
            _ => {}
        }
    }
    Err(Error::Connection("this is not a SQL Server".into()))
}

/// The messages of the TLS handshake travel inside packets, and nothing after them does.
struct Tunnel {
    tcp: TcpStream,
    wrapping: bool,
    header: Vec<u8>,
    /// Bytes of the current packet that were not read yet.
    left: usize,
    out: Vec<u8>,
    sent: usize,
}

impl Tunnel {
    fn new(tcp: TcpStream) -> Self {
        Self {
            tcp,
            wrapping: true,
            header: vec![],
            left: 0,
            out: vec![],
            sent: 0,
        }
    }
}

impl AsyncRead for Tunnel {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        out: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        if !self.wrapping {
            return Pin::new(&mut self.tcp).poll_read(cx, out);
        }
        while self.left == 0 {
            let mut bytes = [0; HEADER];
            let mut rest = ReadBuf::new(&mut bytes[self.header.len()..]);
            ready!(Pin::new(&mut self.tcp).poll_read(cx, &mut rest))?;
            if rest.filled().is_empty() {
                return Poll::Ready(Ok(()));
            }
            self.header.extend_from_slice(rest.filled());
            if self.header.len() == HEADER {
                let length = u16::from_be_bytes([self.header[2], self.header[3]]);
                self.left = usize::from(length).saturating_sub(HEADER);
                self.header.clear();
            }
        }
        let mut part = out.take(self.left);
        ready!(Pin::new(&mut self.tcp).poll_read(cx, &mut part))?;
        let count = part.filled().len();
        out.advance(count);
        self.left -= count;
        Poll::Ready(Ok(()))
    }
}

impl AsyncWrite for Tunnel {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        bytes: &[u8],
    ) -> Poll<io::Result<usize>> {
        if !self.wrapping {
            return Pin::new(&mut self.tcp).poll_write(cx, bytes);
        }
        if self.sent > 0 {
            ready!(self.as_mut().poll_flush(cx))?;
        }
        if self.out.is_empty() {
            self.out = vec![PRELOGIN, LAST, 0, 0, 0, 0, 1, 0];
        }
        self.out.extend_from_slice(bytes);
        Poll::Ready(Ok(bytes.len()))
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        let this = &mut *self;
        if !this.out.is_empty() {
            let length = u16::try_from(this.out.len()).map_err(io::Error::other)?;
            this.out[2..4].copy_from_slice(&length.to_be_bytes());
            while this.sent < this.out.len() {
                let rest = &this.out[this.sent..];
                let count = ready!(Pin::new(&mut this.tcp).poll_write(cx, rest))?;
                if count == 0 {
                    return Poll::Ready(Err(io::ErrorKind::WriteZero.into()));
                }
                this.sent += count;
            }
            (this.out, this.sent) = (vec![], 0);
        }
        Pin::new(&mut this.tcp).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.tcp).poll_shutdown(cx)
    }
}

/// For the connections that the user chose not to encrypt. The certificate is not checked: this only
/// hides the password from who listens.
fn login_only() -> Result<ClientConfig> {
    let provider = Arc::new(aws_lc_rs::default_provider());
    let builder = ClientConfig::builder_with_provider(provider.clone());
    let builder = builder
        .with_safe_default_protocol_versions()
        .map_err(|error| Error::Connection(format!("TLS setup failed: {error}")))?;
    Ok(builder
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(Anyone(provider)))
        .with_no_client_auth())
}

#[derive(Debug)]
struct Anyone(Arc<CryptoProvider>);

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

    // Without knowing whose certificate it is, its signature proves nothing. The one that SQL Server
    // makes for itself is of a version that rustls does not even read.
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
        self.0.signature_verification_algorithms.supported_schemes()
    }
}

#[cfg(test)]
mod tests {
    use rowdeo_core::{ConnectConfig, Secret};

    use super::*;
    use crate::client::Client;

    /// As with a certificate that this computer trusts, which the server of the tests has not.
    #[tokio::test]
    async fn everything_is_encrypted() {
        let security = Security {
            tls: Tls::Verify,
            connector: Arc::new(login_only().unwrap()).into(),
            host: ServerName::try_from("localhost").unwrap(),
        };
        let config = ConnectConfig {
            host: "127.0.0.1".into(),
            port: 55700,
            user: "rowdeo".into(),
            file: None,
            password: Secret::new("rowdeo_dev"),
            database: None,
            tls: Tls::Verify,
            read_only: false,
            cluster: Default::default(),
        };
        let client = Client::connect(&config, None, &security).await;
        let mut client = client
            .map_err(|error| error.to_string())
            .expect("start testdata/sqlserver/compose.yml first");
        let sql = "SELECT encrypt_option FROM sys.dm_exec_connections WHERE session_id = @@SPID";
        let rows = client.run(sql, &[]).await.unwrap();
        assert_eq!(rows, [[Some("TRUE".to_owned())]]);
        let long = "SELECT REPLICATE(CAST('x' AS varchar(max)), 1000000)";
        let rows = client.run(long, &[]).await.unwrap();
        assert_eq!(rows[0][0].as_ref().unwrap().len(), 1_000_000);
    }
}
