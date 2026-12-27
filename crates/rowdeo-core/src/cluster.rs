//! A database that is several servers: how the user names them, and what an address says.

use serde::{Deserialize, Serialize};

/// Only for the drivers that have a `Driver::service`.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct Cluster {
    /// Empty when the user gave none.
    pub replica_set: String,
    /// Where the account is. Empty when the user gave none.
    pub auth_database: String,
    /// Path of a file with a certificate and its key. The key is only read to connect.
    pub certificate: String,
    /// What the DNS said, when the host is a name that stands for several servers. Not trusted.
    pub records: Option<Records>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Records {
    pub servers: Vec<(String, u16)>,
    pub texts: Vec<String>,
}

/// An address that the user pasted, cut into the fields of the form. It holds the password, so it
/// has no `Debug`.
#[derive(Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Pasted {
    pub user: String,
    pub password: String,
    /// Several ones are apart by commas, each with its port.
    pub host: String,
    pub port: Option<u16>,
    pub database: String,
    /// The DNS says which servers the host stands for.
    pub srv: bool,
    pub replica_set: String,
    pub auth_database: String,
    pub certificate: String,
    /// What Rowdeo does not do as the address asks.
    pub notes: Vec<String>,
}
