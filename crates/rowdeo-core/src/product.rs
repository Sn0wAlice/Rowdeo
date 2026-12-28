use serde::Serialize;

use crate::{Actions, ConnectConfig, Container, Editor, Error, Result, Routines, Tls};

/// A database the user can choose in the connection form. A driver has one for each database that
/// speaks its protocol. The form is built from this, and nothing else in the extension knows it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Product {
    /// Saved in the user's connections: never changes. Also the name of the logo file.
    pub id: &'static str,
    pub name: &'static str,
    pub address: Address,
    /// The server can keep a connection from writing. Otherwise the connection is shown as
    /// read-write: guessing from the text of a query would be a false promise.
    pub read_only: bool,
    /// One line under the address, for what is easy to get wrong.
    pub hint: Option<&'static str>,
    pub capabilities: Capabilities,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum Address {
    Server {
        /// Usual port in plaintext.
        port: u16,
        /// Usual port with TLS, often the same. `None` when the server cannot do TLS.
        tls_port: Option<u16>,
        /// The server never accepts a connection without a user name.
        user: bool,
    },
    /// A file on this machine.
    File,
    /// An account of a service in the cloud, whose address the driver knows. `ConnectConfig` has its
    /// token as the password, and its id as the user, or nothing when the token is enough.
    Account,
}

/// What a database can do; the UI adapts to it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Capabilities {
    pub foreign_keys: bool,
    /// The first level of the tree is the databases of a server, and `ConnectConfig::database` opens
    /// a session in any of them. `None` when there is only one, or when this was not tried.
    pub databases: Option<Databases>,
    /// `Session::explain` works without running the statement.
    pub explain: bool,
    /// It also works with `measure`.
    pub measure: bool,
    /// To plan a statement, the server may run its functions and its subqueries, which may write.
    pub planning_runs: bool,
    /// `Session::explore` works.
    pub explore: bool,
    /// `Session::search` works.
    pub search: bool,
    /// The queries of `compose` were run on a real server.
    pub builder: bool,
    /// `list::spread` was tried on a real server: linked blocks can look for a list of values.
    pub lists: bool,
    /// `Session::import` works.
    pub import: bool,
    /// `Session::listen` works.
    pub listen: bool,
    /// `Session::contents` and `Session::backup` work.
    pub backup: bool,
    /// A backup can be brought back: `Session::archive` and `Session::restore` work, or it is a file.
    pub restore: bool,
    /// It can also make the table. `None` when it cannot.
    pub new_table: Option<Container>,
    /// A transaction can stay open while the user thinks: `Execution::transaction` works, and the
    /// server neither ignores it nor forgets it after a moment.
    pub transactions: bool,
    /// What `Session::plan_action` does to a whole table or view, on a read-write connection.
    pub actions: Actions,
    /// `Session::indexes` works, on the node that `new_table` says. Only with an `editor`, which
    /// writes the statements.
    pub indexes: bool,
    /// `migrations::read` was tried on a real server, on the node that `new_table` says.
    pub migrations: bool,
    /// `Session::activity` and `Session::end` were tried on a real server.
    pub activity: bool,
    /// `Session::accounts` and the changes of `access` were tried on a real server.
    pub access: Option<crate::access::Access>,
    /// What the form of `Session::design` offers, on a read-write connection. A new table goes where
    /// `new_table` says.
    pub editor: Option<Editor>,
    /// `structure::compare` was tried on a real server, between two nodes that `new_table` says. Only
    /// with an `editor`.
    pub structure: bool,
    /// What holds the tables that `Session::overview` reads. `None` when it does not work.
    pub diagram: Option<Container>,
    /// What holds the procedures and functions that `Session::routines` reads. `None` when it does
    /// not work.
    pub routines: Option<Routines>,
}

/// What a query can name from the database it runs in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Databases {
    /// Only what is in that database.
    Apart,
    /// The tables of the others too, by their full name.
    Together,
}

impl Product {
    /// Refuses what the form does not offer, so that no driver can forget to.
    pub fn check(&self, config: &ConnectConfig) -> Result<()> {
        let refuse = |why: &str| Err(Error::Unsupported(format!("{} {why}", self.name)));
        if config.read_only && !self.read_only {
            return refuse("cannot enforce read-only: turn it off to connect");
        }
        match self.address {
            Address::Server { .. } if config.host.is_empty() => refuse("needs a host"),
            Address::Server { tls_port: None, .. } if config.tls == Tls::Verify => {
                refuse("cannot encrypt the connection: turn encryption off to connect")
            }
            Address::File if config.file.is_none() => refuse("needs a file"),
            _ => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refuses_what_the_product_cannot_do() {
        let mut product = Product {
            id: "p",
            name: "P",
            address: Address::Server {
                port: 1,
                tls_port: None,
                user: false,
            },
            read_only: false,
            hint: None,
            capabilities: Capabilities::default(),
        };
        let mut config: ConnectConfig =
            serde_json::from_str(r#"{ "host": "h", "tls": "disable", "readOnly": false }"#)
                .unwrap();
        assert!(product.check(&config).is_ok());
        config.tls = Tls::Verify;
        assert!(product.check(&config).is_err());
        config.tls = Tls::Disable;
        config.read_only = true;
        assert!(product.check(&config).is_err());
        product.read_only = true;
        assert!(product.check(&config).is_ok());
        product.address = Address::File;
        assert!(product.check(&config).is_err());
        config.file = Some("f".into());
        assert!(product.check(&config).is_ok());
    }
}
