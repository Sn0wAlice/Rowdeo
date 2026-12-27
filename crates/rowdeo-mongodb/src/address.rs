//! Which servers an address stands for: `mongodb://`, `mongodb+srv://`, and lists of hosts. An
//! error never repeats a value, since a password with a `/` in it can end up anywhere.

use std::{fmt, net::IpAddr};

use percent_encoding::percent_decode_str;
use rowdeo_core::{
    Error, Result,
    cluster::{Pasted, Records},
};

pub const PORT: u16 = 27017;

/// They change nothing to what Rowdeo reads or writes, or it has its own way. The user is told.
const UNUSED: &[&str] = &[
    "appname",
    "compressors",
    "connecttimeoutms",
    "heartbeatfrequencyms",
    "journal",
    "localthresholdms",
    "maxconnecting",
    "maxidletimems",
    "maxpoolsize",
    "maxstalenessseconds",
    "minpoolsize",
    "readconcernlevel",
    "readpreference",
    "readpreferencetags",
    "retryreads",
    "retrywrites",
    "servermonitoringmode",
    "serverselectiontimeoutms",
    "serverselectiontryonce",
    "sockettimeoutms",
    "srvmaxhosts",
    "timeoutms",
    "uuidrepresentation",
    "w",
    "waitqueuetimeoutms",
    "wtimeoutms",
    "zlibcompressionlevel",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Server {
    pub host: String,
    pub port: u16,
}

impl fmt::Display for Server {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.host.contains(':') {
            true => write!(f, "[{}]:{}", self.host, self.port),
            false => write!(f, "{}:{}", self.host, self.port),
        }
    }
}

impl Server {
    /// `port` when the text has none.
    pub fn read(text: &str, port: u16) -> Result<Self> {
        let odd = || wrong("a host is not written as name:port");
        let (host, port) = match text.strip_prefix('[').and_then(|rest| rest.split_once(']')) {
            Some((host, "")) => (host, port),
            Some((host, rest)) => (host, number(rest.strip_prefix(':')).ok_or_else(odd)?),
            // An IPv6 address without its brackets.
            None if text.matches(':').count() > 1 => (text, port),
            None => match text.split_once(':') {
                Some((host, port)) => (host, number(Some(port)).ok_or_else(odd)?),
                None => (text, port),
            },
        };
        let is_name = |c: char| c.is_alphanumeric() || "-._".contains(c);
        let is_valid = host.parse::<IpAddr>().is_ok() || host.chars().all(is_name);
        if host.is_empty() || !is_valid {
            return Err(odd());
        }
        let host = host.to_lowercase();
        Ok(Self { host, port })
    }

    /// Those of the field of the form.
    pub fn list(text: &str, port: u16) -> Result<Vec<Self>> {
        let servers = text.split(',').map(|one| Self::read(one.trim(), port));
        servers.collect()
    }

    /// Nobody else can listen in between.
    pub fn is_local(&self) -> bool {
        let address = self.host.parse::<IpAddr>();
        self.host == "localhost" || address.is_ok_and(|address| address.is_loopback())
    }
}

fn number(port: Option<&str>) -> Option<u16> {
    port?.parse().ok().filter(|port| *port > 0)
}

/// Cuts what the user pasted into the fields of the form.
pub fn read(text: &str) -> Result<Pasted> {
    let text = text.trim();
    let (scheme, rest) = text.split_once("://").unwrap_or_default();
    let srv = match &*scheme.to_lowercase() {
        "mongodb" => false,
        "mongodb+srv" => true,
        _ => {
            return Err(wrong("it does not start with mongodb:// or mongodb+srv://"));
        }
    };
    let end = rest.find(['/', '?']).unwrap_or(rest.len());
    let (servers, rest) = rest.split_at(end);
    // Otherwise the end of a password would pass for a database or an option.
    if rest.contains('@') || servers.matches('@').count() > 1 {
        return Err(wrong(
            "the user name or the password has a character such as @ / or ? that must be written with a %, or typed in its own field",
        ));
    }
    let (account, servers) = match servers.split_once('@') {
        Some((account, servers)) => (account, servers),
        None => ("", servers),
    };
    let (user, password) = account.split_once(':').unwrap_or((account, ""));
    let (database, options) = rest.split_once('?').unwrap_or((rest, ""));
    let mut read = Pasted {
        user: decoded(user)?,
        password: decoded(password)?,
        database: decoded(database.trim_start_matches('/'))?,
        srv,
        ..Pasted::default()
    };
    if servers.to_lowercase().contains("%2f") {
        return Err(wrong("Rowdeo does not connect through a socket file"));
    }
    if srv {
        if servers.contains([',', ':']) {
            return Err(wrong(
                "after mongodb+srv:// comes one name, without a port: the DNS gives the servers",
            ));
        }
        read.host = Server::read(servers, PORT)?.host;
    } else {
        let mut servers = Server::list(servers, PORT)?;
        read.port = servers.first().map(|server| server.port);
        read.host = match &mut *servers {
            [one] => std::mem::take(&mut one.host),
            all => {
                let all: Vec<_> = all.iter().map(ToString::to_string).collect();
                all.join(",")
            }
        };
    }
    options_of(options, &mut read)?;
    Ok(read)
}

fn options_of(options: &str, read: &mut Pasted) -> Result<()> {
    let mut unused = vec![];
    let mut mechanism = String::new();
    let mut passphrase = String::new();
    let mut is_direct = false;
    for option in options.split(['&', ';']).filter(|one| !one.is_empty()) {
        let (name, value) = option.split_once('=').unwrap_or((option, ""));
        let value = decoded(value)?;
        let is_true = value.eq_ignore_ascii_case("true");
        match &*name.to_lowercase() {
            "replicaset" => read.replica_set = value,
            "authsource" => read.auth_database = value,
            "authmechanism" => mechanism = value.to_uppercase(),
            "tlscertificatekeyfile" => read.certificate = value,
            "tlscertificatekeyfilepassword" => passphrase = value,
            "directconnection" => is_direct = is_true,
            // As the form does already.
            "tls" | "ssl" if is_true => {}
            "tls" | "ssl" => read.notes.push(
                "The address asks for no encryption: Rowdeo did not turn it off. If this server really has none, choose it below.".into(),
            ),
            "tlsinsecure" | "tlsallowinvalidcertificates" | "tlsallowinvalidhostnames"
            | "tlsdisableocspendpointcheck" | "tlsdisablecertificaterevocationcheck"
                if !is_true => {}
            "tlsinsecure" | "tlsallowinvalidcertificates" | "tlsallowinvalidhostnames"
            | "tlsdisableocspendpointcheck" | "tlsdisablecertificaterevocationcheck" => {
                return Err(wrong(&format!(
                    "{name} asks not to check the server, and Rowdeo always does. Remove it, and have your system trust the authority of this server if it does not"
                )));
            }
            "tlscafile" => read.notes.push(
                "tlsCAFile is not used: Rowdeo trusts the authorities that your system trusts. Add this one there.".into(),
            ),
            "loadbalanced" if is_true => return Err(balanced()),
            "loadbalanced" => {}
            lower if UNUSED.contains(&lower) => unused.push(name),
            _ if name.chars().all(|c| c.is_ascii_alphanumeric()) => {
                return Err(wrong(&format!(
                    "Rowdeo does not know what to do with the option {name}. Remove it if you can do without"
                )));
            }
            _ => return Err(wrong("its options cannot be read")),
        }
    }
    match &*mechanism {
        "" | "DEFAULT" | "SCRAM-SHA-256" => {}
        "SCRAM-SHA-1" => read.notes.push(
            "The address asks for SCRAM-SHA-1: Rowdeo uses SCRAM-SHA-256 where the account has it."
                .into(),
        ),
        "MONGODB-X509" if read.certificate.is_empty() => read.notes.push(
            "This account signs in with a certificate: choose its file below, and leave the user empty."
                .into(),
        ),
        "MONGODB-X509" => {}
        "PLAIN" => return Err(wrong("Rowdeo cannot sign in with LDAP (PLAIN)")),
        "GSSAPI" => return Err(wrong("Rowdeo cannot sign in with Kerberos (GSSAPI)")),
        _ => {
            return Err(wrong(
                "Rowdeo cannot sign in as authMechanism asks: it knows passwords (SCRAM) and certificates (MONGODB-X509)",
            ));
        }
    }
    if mechanism == "MONGODB-X509" {
        // The server reads the name of the account in the certificate.
        read.user.clear();
        read.auth_database.clear();
        read.password = std::mem::take(&mut passphrase);
    }
    if !passphrase.is_empty() {
        return Err(wrong(
            "Rowdeo opens the key of a certificate with a passphrase only when the certificate signs in, without a user and a password",
        ));
    }
    if is_direct {
        if read.srv || read.host.contains(',') {
            return Err(wrong("directConnection only goes with one server"));
        }
        // Alone and without the name of its set, a server is the only one Rowdeo talks to.
        read.replica_set.clear();
    }
    if !unused.is_empty() {
        let unused = unused.join(", ");
        read.notes.push(format!("Not used by Rowdeo: {unused}."));
    }
    Ok(())
}

/// What the DNS says of `name`, once it is what it may say.
pub struct Found {
    pub servers: Vec<Server>,
    pub replica_set: Option<String>,
    pub auth_database: Option<String>,
}

pub fn found(name: &str, records: &Records) -> Result<Found> {
    let odd = |why: &str| Err(Error::Connection(format!("DNS answer refused: {why}")));
    let name = name.trim_end_matches('.').to_lowercase();
    if name.parse::<IpAddr>().is_ok() {
        return odd("a mongodb+srv address needs a name, not an IP address.");
    }
    // Who answers for the DNS could otherwise send the password of the user anywhere. A short name
    // has no parent of its own, so its servers must be below it.
    let labels = name.split('.').count();
    let domain = match name.split_once('.') {
        Some((_, parent)) if labels > 2 => format!(".{parent}"),
        _ => format!(".{name}"),
    };
    if records.servers.is_empty() {
        return Err(Error::Connection(format!(
            "The DNS lists no server for {name}: check this name."
        )));
    }
    let mut servers = vec![];
    for (host, port) in &records.servers {
        let server = Server::read(host.trim_end_matches('.'), *port);
        match server {
            Ok(server) if server.host.ends_with(&domain) && *port > 0 => servers.push(server),
            _ => {
                return odd(&format!(
                    "it lists a server that is not in the domain {}. Somebody may be trying to send you elsewhere.",
                    &domain[1..]
                ));
            }
        }
    }
    let mut found = Found {
        servers,
        replica_set: None,
        auth_database: None,
    };
    let text = match &*records.texts {
        [] => return Ok(found),
        [text] => text,
        _ => return odd("it has several TXT records for this name, and only one is allowed."),
    };
    for option in text.split('&').filter(|one| !one.is_empty()) {
        let (option, value) = option.split_once('=').unwrap_or((option, ""));
        match &*option.to_lowercase() {
            "authsource" => found.auth_database = Some(decoded(value)?),
            "replicaset" => found.replica_set = Some(decoded(value)?),
            "loadbalanced" if value.eq_ignore_ascii_case("true") => return Err(balanced()),
            "loadbalanced" => {}
            _ => {
                return odd(
                    "its TXT record sets something else than authSource, replicaSet and loadBalanced.",
                );
            }
        }
    }
    Ok(found)
}

fn decoded(text: &str) -> Result<String> {
    let text = percent_decode_str(text).decode_utf8();
    text.map(Into::into)
        .map_err(|_| wrong("a % in it is not followed by a character in UTF-8"))
}

fn balanced() -> Error {
    Error::Unsupported(
        "Rowdeo cannot talk to MongoDB behind a load balancer (loadBalanced).".into(),
    )
}

fn wrong(why: &str) -> Error {
    Error::Unsupported(format!("This address cannot be used: {why}."))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cuts_an_address_into_fields() {
        let one = read(" mongodb://al%40ice:p%3Aw%25@Db.example.com/shop?authSource=admin&retryWrites=true&w=majority ").ok().unwrap();
        assert_eq!((&*one.user, &*one.password), ("al@ice", "p:w%"));
        assert_eq!((&*one.host, one.port), ("db.example.com", Some(27017)));
        assert_eq!((&*one.database, &*one.auth_database), ("shop", "admin"));
        assert_eq!(one.notes, ["Not used by Rowdeo: retryWrites, w."]);
        assert!(!one.srv);

        let set = read("mongodb://a:1,[::1],b/?replicaSet=rs&tls=true")
            .ok()
            .unwrap();
        assert_eq!(set.host, "a:1,[::1]:27017,b:27017");
        assert_eq!((&*set.replica_set, set.notes.len()), ("rs", 0));
        assert_eq!(Server::list(&set.host, 5).unwrap().len(), 3);

        let srv = read("mongodb+srv://u:p@c0.ab1.mongodb.net").ok().unwrap();
        assert_eq!(
            (&*srv.host, srv.port, srv.srv),
            ("c0.ab1.mongodb.net", None, true)
        );

        let x509 = read("mongodb://CN%3Dme@h/?authMechanism=MONGODB-X509&authSource=$external&tlsCertificateKeyFile=/k.pem&tlsCertificateKeyFilePassword=s").ok().unwrap();
        assert_eq!((&*x509.user, &*x509.password), ("", "s"));
        assert_eq!((&*x509.auth_database, &*x509.certificate), ("", "/k.pem"));

        let plain = read("mongodb://h/?ssl=false&directConnection=true&replicaSet=rs")
            .ok()
            .unwrap();
        assert_eq!((plain.notes.len(), &*plain.replica_set), (1, ""));
    }

    #[test]
    fn refuses_what_it_would_ignore_and_never_repeats_a_secret() {
        for text in [
            "postgres://u:hunter2@h",
            "mongodb://u:hunter2@h:0",
            "mongodb://u:hunter2@",
            "mongodb://u:hunter2@h:hunter2",
            "mongodb://u:hun/ter2@h",
            "mongodb://u:hun?ter2@h",
            "mongodb://u:hun@ter2@h",
            "mongodb://u:hunter2@%2Ftmp%2Fmongodb.sock",
            "mongodb://u:hunter2@h/?tlsInsecure=true",
            "mongodb://u:hunter2@h/?tlsAllowInvalidCertificates=true",
            "mongodb://u:hunter2@h/?tlsAllowInvalidHostnames=true",
            "mongodb://u:hunter2@h/?proxyHost=hunter2",
            "mongodb://u:hunter2@h/?authMechanismProperties=AWS_SESSION_TOKEN:hunter2",
            "mongodb://u:hunter2@h/?authMechanism=PLAIN",
            "mongodb://u:hunter2@h/?authMechanism=GSSAPI",
            "mongodb://u:hunter2@h/?authMechanism=MONGODB-AWS",
            "mongodb://u:hunter2@h/?tlsCertificateKeyFilePassword=hunter2",
            "mongodb://u:hunter2@h/?loadBalanced=true",
            "mongodb://u:hunter2@a,b/?directConnection=true",
            "mongodb+srv://u:hunter2@a.b.c:27017",
            "mongodb+srv://u:hunter2@a.b.c,d.b.c",
            "mongodb+srv://u:hunter2@a.b.c/?srvServiceName=other",
        ] {
            let error = read(text)
                .err()
                .unwrap_or_else(|| panic!("{text}"))
                .to_string();
            assert!(!error.contains("ter2"), "{error}");
        }
    }

    #[test]
    fn does_not_trust_the_dns() {
        let records = |servers: &[&str], texts: &[&str]| Records {
            servers: servers.iter().map(|host| ((*host).into(), 27017)).collect(),
            texts: texts.iter().map(|text| (*text).into()).collect(),
        };
        let name = "c0.ab1.example.net";
        let good = records(
            &["s1.ab1.example.net.", "S2.ab1.example.net"],
            &["authSource=admin&replicaSet=rs"],
        );
        let good = found(name, &good).ok().unwrap();
        assert_eq!(good.servers[1].to_string(), "s2.ab1.example.net:27017");
        assert_eq!(good.replica_set.as_deref(), Some("rs"));
        for (name, servers, texts) in [
            (name, &[][..], &[][..]),
            (name, &["evil.com"], &[]),
            (name, &["s1.ab1.example.net", "evil.com"], &[]),
            (name, &["s1.evilab1.example.net"], &[]),
            (name, &["ab1.example.net"], &[]),
            (name, &["ab1.example.net.evil.com"], &[]),
            (name, &["u:p@x.ab1.example.net"], &[]),
            ("example.net", &["example.net"], &[]),
            ("example.net", &["other.net"], &[]),
            ("localhost", &["evil.com"], &[]),
            ("10.0.0.1", &["10.0.0.1"], &[]),
            (name, &["s1.ab1.example.net"], &["tls=false"]),
            (name, &["s1.ab1.example.net"], &["tlsInsecure=true"]),
            (name, &["s1.ab1.example.net"], &["loadBalanced=true"]),
            (
                name,
                &["s1.ab1.example.net"],
                &["authSource=a", "authSource=b"],
            ),
        ] {
            let refused = found(name, &records(servers, texts));
            assert!(refused.is_err(), "{name} {servers:?} {texts:?}");
        }
        assert!(found("example.net", &records(&["db.example.net"], &[])).is_ok());
    }
}
