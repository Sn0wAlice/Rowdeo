//! Which server to talk to, and how to sign in there.

use std::{
    collections::HashSet,
    io::ErrorKind,
    sync::{Arc, Mutex},
    time::Duration,
};

use bson::{Document, doc};
use rowdeo_core::{ConnectConfig, Error, Result, Tls, tls_config};
use rustls::pki_types::ServerName;
use tokio::{
    net::TcpStream,
    task::JoinSet,
    time::{Instant, sleep, timeout, timeout_at},
};
use tokio_rustls::TlsConnector;

use crate::{
    address::{self, Server},
    certificate,
    client::{AUTHENTICATION_FAILED, Client, Stream, bytes, io_error, payload},
    scram::{Hash, Scram},
};

/// Long enough for an election.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
/// For one server among several.
const ANSWER_TIMEOUT: Duration = Duration::from_secs(5);
/// For the primary, once another member could do.
const PRIMARY_TIMEOUT: Duration = Duration::from_secs(1);
const PAUSE: Duration = Duration::from_millis(500);
/// Of a replica set, for every version.
const MOST_MEMBERS: usize = 50;

/// Opens connections with the user's settings.
pub struct Connector {
    pub config: ConnectConfig,
    /// The one that `db` stands for.
    pub database: String,
    /// `None` for plaintext.
    tls: Option<TlsConnector>,
    /// Those that the user or the DNS named.
    seeds: Vec<Server>,
    /// Empty when nobody named it.
    replica_set: String,
    auth_database: String,
    /// The user named one server, and wants no other.
    is_direct: bool,
    /// The last one found.
    primary: Mutex<Option<Server>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Role {
    /// It accepts writes: alone, the primary of its replica set, or the router of a cluster.
    Primary,
    Secondary,
    /// It starts, stops, or only votes.
    Other,
}

struct Greeted {
    client: Client,
    hello: Document,
    role: Role,
}

impl Connector {
    pub fn new(config: ConnectConfig) -> Result<Self> {
        let cluster = &config.cluster;
        let mut replica_set = cluster.replica_set.clone();
        let mut auth_database = cluster.auth_database.clone();
        let seeds = match &cluster.records {
            None => Server::list(&config.host, config.port)?,
            Some(_) if config.tls == Tls::Disable => {
                return Err(Error::Unsupported(
                    "The servers of a mongodb+srv address are only reached with TLS.".into(),
                ));
            }
            Some(records) => {
                let found = address::found(&config.host, records)?;
                // What the user says wins.
                if replica_set.is_empty() {
                    replica_set = found.replica_set.unwrap_or_default();
                }
                if auth_database.is_empty() {
                    auth_database = found.auth_database.unwrap_or_default();
                }
                found.servers
            }
        };
        let tls = match config.tls {
            Tls::Verify => {
                let mut tls = tls_config()?;
                if !cluster.certificate.is_empty() {
                    // With a user, the password is the one of the user.
                    let passphrase = match config.user.is_empty() {
                        true => config.password.expose(),
                        false => "",
                    };
                    certificate::show(&mut tls, &cluster.certificate, passphrase)?;
                }
                Some(TlsConnector::from(Arc::new(tls)))
            }
            Tls::Disable if !cluster.certificate.is_empty() => {
                return Err(Error::Unsupported(
                    "A client certificate only works with TLS: turn encryption on.".into(),
                ));
            }
            Tls::Disable => None,
        };
        // As in the shell.
        let database = config.database.clone().filter(|name| !name.is_empty());
        Ok(Self {
            database: database.unwrap_or_else(|| "test".into()),
            is_direct: seeds.len() == 1 && replica_set.is_empty() && cluster.records.is_none(),
            tls,
            seeds,
            replica_set,
            auth_database,
            primary: Mutex::default(),
            config,
        })
    }

    /// Each connection may reach another server, so each one is checked.
    pub async fn connect(&self) -> Result<Client> {
        let slow = |_| Error::Connection("the server did not answer in time".into());
        let (server, mut client) = match self.is_direct {
            true => timeout(CONNECT_TIMEOUT, self.reach_one())
                .await
                .map_err(slow)??,
            false => self.find().await?,
        };
        let ready = async {
            if !self.config.user.is_empty() {
                self.log_in(&mut client, &server).await?;
            } else if !self.config.cluster.certificate.is_empty() {
                let command = doc! { "authenticate": 1, "mechanism": "MONGODB-X509" };
                client.ask("$external", command).await?;
            }
            match self.config.read_only {
                true => client.check_guard(&self.database).await,
                false => Ok(()),
            }
        };
        timeout(CONNECT_TIMEOUT, ready).await.map_err(slow)??;
        Ok(client)
    }

    fn greet(&self, server: &Server) -> impl Future<Output = Result<Greeted>> + Send + use<> {
        greet(server.clone(), self.tls.clone(), self.config.read_only)
    }

    async fn reach_one(&self) -> Result<(Server, Client)> {
        let server = self.seeds[0].clone();
        let found = self.greet(&server).await?;
        match found.role {
            Role::Primary => {}
            Role::Secondary if self.config.read_only => {}
            Role::Secondary => {
                let set = found.hello.get_str("setName").unwrap_or_default();
                let primary = match found.hello.get_str("primary") {
                    Ok(primary) => format!("Its primary is {primary}."),
                    Err(_) => "It has no primary now.".into(),
                };
                return Err(Error::Connection(format!(
                    "{server} is a secondary of the replica set {set}, and only the primary accepts changes. {primary}\nEnter {set} as the replica set for Rowdeo to find it, or make this connection read-only."
                )));
            }
            Role::Other => {
                return Err(Error::Connection(format!(
                    "{server} answers, but cannot be read now: it is starting, or it only votes in its replica set."
                )));
            }
        }
        Ok((server, found.client))
    }

    /// The primary, or another member for who only reads. Waits while the members choose one.
    async fn find(&self) -> Result<(Server, Client)> {
        let known = self.known_primary();
        if let Some(server) = known
            && let Ok(Ok(found)) = timeout(PRIMARY_TIMEOUT, self.greet(&server)).await
            && found.role == Role::Primary
            && self.stranger(&found.hello).is_none()
        {
            return Ok((server, found.client));
        }
        let end = Instant::now() + CONNECT_TIMEOUT;
        loop {
            match self.ask_all().await {
                Ok(found) => return Ok(found),
                Err((true, _)) if Instant::now() + PAUSE < end => sleep(PAUSE).await,
                Err((_, error)) => return Err(error),
            }
        }
    }

    fn known_primary(&self) -> Option<Server> {
        self.primary.lock().ok()?.clone()
    }

    /// Asks every server at once, and those they tell of. The error says whether to try again.
    // ponytail: the first primary to answer is taken. One that was just cut from the others still
    // says that it is the primary for ten seconds; the server then refuses to confirm what it writes.
    async fn ask_all(&self) -> Result<(Server, Client), (bool, Error)> {
        let mut asked: HashSet<String> = HashSet::new();
        let mut asking = JoinSet::new();
        let mut ask = |server: Server, asking: &mut JoinSet<_>| {
            if asked.len() < MOST_MEMBERS && asked.insert(server.to_string()) {
                let greeting = timeout(ANSWER_TIMEOUT, self.greet(&server));
                asking.spawn(async move { (server, greeting.await) });
            }
        };
        for server in &self.seeds {
            ask(server.clone(), &mut asking);
        }
        let mut end = Instant::now() + 2 * ANSWER_TIMEOUT;
        let mut secondary = None;
        let mut has_members = false;
        let mut said = vec![];
        while let Ok(Some(answer)) = timeout_at(end, asking.join_next()).await {
            let Ok((server, answer)) = answer else {
                continue;
            };
            let found = match answer {
                Ok(Ok(found)) => found,
                Ok(Err(error)) => {
                    said.push(format!("{server}: {error}"));
                    continue;
                }
                Err(_) => {
                    said.push(format!("{server}: no answer in time"));
                    continue;
                }
            };
            if let Some(why) = self.stranger(&found.hello) {
                said.push(format!("{server}: {why}"));
                continue;
            }
            if found.role == Role::Primary {
                if let Ok(mut primary) = self.primary.lock() {
                    *primary = Some(server.clone());
                }
                return Ok((server, found.client));
            }
            has_members = true;
            for member in members(&found.hello) {
                ask(member, &mut asking);
            }
            if found.role == Role::Secondary {
                said.push(format!("{server}: secondary"));
                if self.config.read_only && secondary.is_none() {
                    secondary = Some((server, found.client));
                    end = end.min(Instant::now() + PRIMARY_TIMEOUT);
                }
            } else {
                said.push(format!("{server}: neither primary nor secondary"));
            }
        }
        if let Some(found) = secondary {
            return Ok(found);
        }
        said.sort();
        let said = said.join("\n");
        let what = match (has_members, self.config.read_only) {
            (false, _) => "No server of this address could be used.",
            (true, true) => "No member of this replica set can be read now.",
            (true, false) => {
                "This replica set has no primary that Rowdeo can reach, and only a primary accepts changes. Its members may be choosing one, or too few of them are left: a read-only connection may still work."
            }
        };
        Err((has_members, Error::Connection(format!("{what}\n{said}"))))
    }

    /// Why this server is not one of those that the user means.
    fn stranger(&self, hello: &Document) -> Option<String> {
        let is_router = matches!(hello.get_str("msg"), Ok("isdbgrid"));
        match hello.get_str("setName") {
            Ok(set) if !self.replica_set.is_empty() && set != self.replica_set => Some(format!(
                "it is in the replica set {set}, not {}",
                self.replica_set
            )),
            Ok(_) => None,
            Err(_) if is_router && self.replica_set.is_empty() => None,
            // A server that starts does not say its set yet.
            Err(_) if hello.get_bool("isreplicaset").unwrap_or(false) => {
                Some("its replica set is not ready".into())
            }
            Err(_) if !self.replica_set.is_empty() => Some("it is not in a replica set".into()),
            // Any of them could answer first, and they do not hold the same data.
            Err(_) if self.seeds.len() > 1 => {
                Some("it is alone, and not in a replica set with the others".into())
            }
            Err(_) => None,
        }
    }

    pub fn is_encrypted(&self) -> bool {
        self.tls.is_some()
    }

    /// The accounts are usually in `admin`, and sometimes in the database that they can read.
    async fn log_in(&self, client: &mut Client, server: &Server) -> Result<()> {
        let own = &*self.database;
        let databases = match &*self.auth_database {
            "" if own == "admin" || self.config.database.is_none() => vec!["admin"],
            "" => vec!["admin", own],
            given => vec![given],
        };
        let mut refused = None;
        for database in &databases {
            let hash = match self.hash(client, database).await? {
                Some(hash) => hash,
                // The server never says that it does not know somebody: neither does Rowdeo.
                None if *database == databases[databases.len() - 1] && refused.is_none() => {
                    Hash::Sha256
                }
                None => continue,
            };
            // Whoever is in the middle could have hidden that the account has better.
            if hash == Hash::Sha1 && self.tls.is_none() && !server.is_local() {
                return Err(Error::Connection(
                    "The server says that this account only has SCRAM-SHA-1. That is weak, and without encryption somebody else may be the one who says so: turn TLS on, or set the password of this account again on a recent server to give it SCRAM-SHA-256.".into(),
                ));
            }
            match self.prove(client, database, hash).await {
                Err(error @ Error::Server { .. }) if has_failed(&error) => refused = Some(error),
                done => return done,
            }
        }
        Err(refused.unwrap_or_else(|| Error::Connection("authentication failed".into())))
    }

    /// The best way to sign in that this account has, if the server knows it.
    async fn hash(&self, client: &mut Client, database: &str) -> Result<Option<Hash>> {
        let account = format!("{database}.{}", self.config.user);
        let hello = doc! { "hello": 1, "saslSupportedMechs": account };
        let answer = client.ask("admin", hello).await?;
        let Ok(offered) = answer.get_array("saslSupportedMechs") else {
            return Ok(None);
        };
        let offers = |hash: &Hash| offered.iter().any(|one| one.as_str() == Some(hash.name()));
        Ok([Hash::Sha256, Hash::Sha1].into_iter().find(offers))
    }

    async fn prove(&self, client: &mut Client, database: &str, hash: Hash) -> Result<()> {
        let scram = Scram::new(hash, &self.config.user)?;
        let start = doc! {
            "saslStart": 1,
            "mechanism": hash.name(),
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
        Ok(())
    }
}

/// The name in the certificate must be the one of `server`, whoever told of it.
async fn greet(server: Server, tls: Option<TlsConnector>, guarded: bool) -> Result<Greeted> {
    let stream = TcpStream::connect((&*server.host, server.port))
        .await
        .map_err(io_error)?;
    stream.set_nodelay(true).map_err(io_error)?;
    let stream = stream.into_std().map_err(io_error)?;
    let socket = Arc::new(stream.try_clone().map_err(io_error)?);
    let stream = TcpStream::from_std(stream).map_err(io_error)?;
    let stream: Box<dyn Stream> = match tls {
        Some(tls) => {
            let name = ServerName::try_from(server.host)
                .map_err(|_| Error::Connection("this host name is not valid".into()))?;
            let stream = tls.connect(name, stream).await.map_err(|error| {
                let hint = match error.kind() {
                    ErrorKind::UnexpectedEof | ErrorKind::ConnectionReset => {
                        ". This server may have no TLS."
                    }
                    _ => "",
                };
                Error::Connection(format!("error performing TLS handshake: {error}{hint}"))
            })?;
            Box::new(stream)
        }
        None => Box::new(stream),
    };
    let mut client = Client::new(stream, socket, guarded);
    let hello = doc! {
        "hello": 1,
        "client": {
            "driver": { "name": "Rowdeo", "version": env!("CARGO_PKG_VERSION") },
            "os": { "type": std::env::consts::OS },
        },
    };
    let hello = client.ask("admin", hello).await?;
    let is = |field| hello.get_bool(field).unwrap_or(false);
    let role = match () {
        () if is("isWritablePrimary") => Role::Primary,
        () if is("secondary") => Role::Secondary,
        () => Role::Other,
    };
    client.secondary = role != Role::Primary;
    // A replica set, or the router of a sharded cluster.
    client.transactions =
        hello.contains_key("setName") || matches!(hello.get_str("msg"), Ok("isdbgrid"));
    Ok(Greeted {
        client,
        hello,
        role,
    })
}

/// Those that a member tells of. Hidden ones are not among them.
fn members(hello: &Document) -> Vec<Server> {
    let lists = ["hosts", "passives"].map(|field| hello.get_array(field));
    let names = lists.into_iter().flatten().flatten();
    let names = names.filter_map(|name| Server::read(name.as_str()?, address::PORT).ok());
    names.collect()
}

fn has_failed(error: &Error) -> bool {
    matches!(error, Error::Server { code: Some(code), .. } if *code == AUTHENTICATION_FAILED.to_string())
}
