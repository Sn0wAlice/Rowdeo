//! Users, roles, who is in which, and what each may do. A user is a name and the place it connects
//! from: `ada` from here and `ada` from there are two.

use std::fmt::Write;

use aws_lc_rs::digest::{SHA1_FOR_LEGACY_USE_ONLY, digest};
use rowdeo_core::{
    Error, NodeKind, Planned, Result,
    access::{
        Access, Account, AccountKind, Accounts, Cells, Change, HIDDEN, MOST_RIGHTS, Maker,
        Membership, Password, Right, Rights, Scope, Who,
    },
};

use crate::{
    activity::{named, rows},
    client::Client,
    quote,
    value::literal,
};

const BOTH: &[AccountKind] = &[AccountKind::User, AccountKind::Role];

const ON_TABLES: &[&str] = &[
    "SELECT",
    "INSERT",
    "UPDATE",
    "DELETE",
    "CREATE",
    "ALTER",
    "DROP",
    "INDEX",
    "REFERENCES",
    "TRIGGER",
    "CREATE VIEW",
    "SHOW VIEW",
];

const ON_DATABASES: &[&str] = &[
    "SELECT",
    "INSERT",
    "UPDATE",
    "DELETE",
    "EXECUTE",
    "CREATE",
    "ALTER",
    "DROP",
    "INDEX",
    "REFERENCES",
    "TRIGGER",
    "CREATE VIEW",
    "SHOW VIEW",
    "CREATE ROUTINE",
    "ALTER ROUTINE",
    "EVENT",
    "LOCK TABLES",
    "CREATE TEMPORARY TABLES",
];

pub const ACCESS: Access = Access {
    wakes: true,
    makers: &[
        Maker {
            kind: AccountKind::User,
            password: Password::Required,
            place: Some(("The host it connects from, or % for any", "%")),
        },
        Maker {
            kind: AccountKind::Role,
            password: Password::None,
            place: None,
        },
    ],
    scopes: &[
        Scope {
            name: "table",
            label: "A table or a view",
            at: &[NodeKind::Table, NodeKind::View],
            to: BOTH,
            privileges: ON_TABLES,
        },
        Scope {
            name: "database",
            label: "A database",
            at: &[NodeKind::Database],
            to: BOTH,
            privileges: ON_DATABASES,
        },
        Scope {
            name: "server",
            label: "The whole server",
            at: &[],
            to: BOTH,
            privileges: &[
                "SELECT",
                "INSERT",
                "UPDATE",
                "DELETE",
                "EXECUTE",
                "CREATE",
                "ALTER",
                "DROP",
                "INDEX",
                "SHOW DATABASES",
                "SHOW VIEW",
                "PROCESS",
                "RELOAD",
                "REPLICATION CLIENT",
                "REPLICATION SLAVE",
                "CREATE USER",
            ],
        },
    ],
};

const MYSQL_USERS: &str = "SELECT user, host,
        account_locked = 'Y' AND password_expired = 'Y' AND authentication_string = '',
        plugin NOT LIKE 'auth\\_socket%' AND authentication_string = '', account_locked,
        password_expired, plugin, NULL, CONCAT(user, '@', host) = CURRENT_USER(),
        user IN ('mysql.sys', 'mysql.session', 'mysql.infoschema')
    FROM mysql.user ORDER BY user, host";

const MARIADB_USERS: &str = "SELECT u.User, u.Host, u.is_role,
        u.plugin IN ('', 'mysql_native_password') AND u.authentication_string = '',
        COALESCE(JSON_VALUE(p.Priv, '$.account_locked'), 0), u.password_expired, u.plugin,
        u.default_role, CONCAT(u.User, '@', u.Host) = CURRENT_USER(), u.User = 'mariadb.sys'
    FROM mysql.user u LEFT JOIN mysql.global_priv p ON p.User = u.User AND p.Host = u.Host
    ORDER BY u.User, u.Host";

const MYSQL_MEMBERS: &str = "SELECT e.TO_USER, e.TO_HOST, e.FROM_USER, e.FROM_HOST,
        e.WITH_ADMIN_OPTION, d.USER IS NOT NULL OR @@activate_all_roles_on_login
            OR JSON_CONTAINS(COALESCE((SELECT JSON_ARRAYAGG(user) FROM mysql.user
                WHERE account_locked = 'Y' AND password_expired = 'Y'), '[]'), JSON_QUOTE(e.TO_USER))
    FROM mysql.role_edges e LEFT JOIN mysql.default_roles d
        ON (d.USER, d.HOST, d.DEFAULT_ROLE_USER, d.DEFAULT_ROLE_HOST)
            = (e.TO_USER, e.TO_HOST, e.FROM_USER, e.FROM_HOST)
    ORDER BY e.FROM_USER, e.FROM_HOST";

/// `d` is empty for a role, whose own roles are always active.
const MARIADB_MEMBERS: &str = "SELECT m.User, m.Host, m.Role, '', m.Admin_option,
        m.Host = '' OR COALESCE(u.default_role, '') = m.Role
    FROM mysql.roles_mapping m LEFT JOIN mysql.user u ON u.User = m.User AND u.Host = m.Host
    ORDER BY m.Role";

/// The same account in both lists, and from what the interface gives back.
fn who(is_role: bool, name: String, host: String) -> Who {
    match is_role {
        true => {
            let place = Some(host).filter(|host| !host.is_empty() && host != "%");
            Who::new(AccountKind::Role, name, place)
        }
        false => Who::new(AccountKind::User, name, Some(host)),
    }
}

fn host_of(who: &Who, mariadb: bool) -> &str {
    let role = if mariadb { "" } else { "%" };
    let none = match who.kind {
        AccountKind::Role => role,
        _ => "%",
    };
    who.place.as_deref().unwrap_or(none)
}

pub async fn accounts(client: &mut Client, mariadb: bool) -> Result<Accounts> {
    let mut accounts: Vec<Account> = vec![];
    let sql = if mariadb { MARIADB_USERS } else { MYSQL_USERS };
    for row in rows(client, sql).await? {
        let mut row = Cells::new(row);
        let (name, host, is_role) = (row.text(), row.text(), row.yes());
        let mut account = Account::new(who(is_role, name, host));
        let (open, locked, expired) = (row.yes(), row.yes(), row.yes());
        let (plugin, default) = (row.cell(), row.cell());
        if !is_role {
            let facts = &mut account.facts;
            if open {
                facts.push("No password: anybody can use it".into());
            }
            if locked {
                facts.push("Locked".into());
            }
            if expired {
                facts.push("Its password is over".into());
            }
            facts.extend(plugin.map(|plugin| format!("Logs in with {plugin}")));
            facts.extend(default.map(|role| format!("Starts with the role {role}")));
        }
        account.me = row.yes();
        if row.yes() {
            account.fixed = Some("The server needs this account for itself: it cannot be changed.");
        }
        accounts.push(account);
    }
    let known: Vec<_> = accounts.iter().map(|account| account.who.clone()).collect();
    let find = |name: &str, host: &str| {
        let is_it = |who: &&Who| who.name == name && host_of(who, mariadb) == host;
        known.iter().position(|who| is_it(&who))
    };
    let sql = if mariadb {
        MARIADB_MEMBERS
    } else {
        MYSQL_MEMBERS
    };
    for row in rows(client, sql).await? {
        let mut row = Cells::new(row);
        let member = find(&row.text(), &row.text());
        let role = find(&row.text(), &row.text());
        let (admin, awake) = (row.yes(), row.yes());
        if let (Some(member), Some(role)) = (member, role) {
            accounts[member].roles.push(Membership {
                role: known[role].clone(),
                asleep: !awake,
                detail: admin.then(|| "can add others".into()),
            });
        }
    }
    Ok(Accounts {
        accounts,
        notes: vec![],
    })
}

/// From the name of a column of the tables of the server, or of one of their sets.
fn privilege(name: &str) -> String {
    let name = name
        .trim_end_matches("_priv")
        .replace('_', " ")
        .to_uppercase();
    match &*name {
        "CREATE TMP TABLE" => "CREATE TEMPORARY TABLES".into(),
        "REPL SLAVE" => "REPLICATION SLAVE".into(),
        "REPL CLIENT" => "REPLICATION CLIENT".into(),
        "SHOW DB" => "SHOW DATABASES".into(),
        "DELETE VERSIONING ROWS" => "DELETE HISTORY".into(),
        _ => name,
    }
}

/// `information_schema` says nothing of the roles of MariaDB, and `SHOW GRANTS` prints the hash of
/// passwords there: hence the tables of the server.
pub async fn rights(client: &mut Client, who: &Who, mariadb: bool) -> Result<Rights> {
    let text = |text: &str| literal(&Some(text.to_owned()));
    let host = host_of(who, mariadb);
    let own = format!("User = {} AND Host = {}", text(&who.name), text(host));
    let mut found = Rights::default();

    let mut whole: Vec<String> = vec![];
    let mut grantable = false;
    if mariadb && who.kind == AccountKind::Role {
        for row in named(client, &format!("SELECT * FROM mysql.user WHERE {own}")).await? {
            let mut names: Vec<_> = row
                .iter()
                .filter(|(name, value)| name.ends_with("_priv") && *value == "Y")
                .map(|(name, _)| privilege(name))
                .collect();
            names.sort();
            grantable |= names.iter().any(|name| name == "GRANT");
            names.retain(|name| name != "GRANT");
            whole.extend(names);
        }
    } else {
        let grantee = text(&format!("'{}'@'{host}'", who.name));
        let sql = format!(
            "SELECT PRIVILEGE_TYPE, IS_GRANTABLE FROM information_schema.USER_PRIVILEGES
             WHERE GRANTEE = {grantee} AND PRIVILEGE_TYPE <> 'USAGE'"
        );
        for row in rows(client, &sql).await? {
            let mut row = Cells::new(row);
            whole.push(row.text());
            grantable |= row.yes();
        }
    }
    if !whole.is_empty() {
        found.rights.push(Right {
            privileges: whole,
            on: "The whole server".into(),
            scope: Some("server"),
            grantable,
            ..Right::default()
        });
    }

    let limit = MOST_RIGHTS + 1;
    let sql = format!("SELECT * FROM mysql.db WHERE {own} ORDER BY Db LIMIT {limit}");
    let mut databases = named(client, &sql).await?;
    found.limit(&mut databases);
    for row in databases {
        let mut privileges: Vec<_> = row
            .iter()
            .filter(|(name, value)| name.ends_with("_priv") && *value == "Y")
            .map(|(name, _)| privilege(name))
            .collect();
        privileges.sort();
        let pattern = row.get("Db").cloned().unwrap_or_default();
        found.rights.push(split(privileges, || Right {
            on: format!(
                "Database {}",
                pattern.replace("\\_", "_").replace("\\%", "%")
            ),
            scope: Some("database"),
            path: vec![pattern.clone()],
            ..Right::default()
        }));
    }
    for (sql, what) in [
        (
            format!(
                "SELECT Db, Table_name, NULL, Table_priv FROM mysql.tables_priv
                 WHERE {own} AND Table_priv <> '' ORDER BY Db, Table_name LIMIT {limit}"
            ),
            Some("table"),
        ),
        (
            format!(
                "SELECT Db, Table_name, CONCAT('column ', Column_name), Column_priv
                 FROM mysql.columns_priv WHERE {own} ORDER BY Db, Table_name, Column_name LIMIT {limit}"
            ),
            None,
        ),
        (
            format!(
                "SELECT Db, Routine_name, LOWER(Routine_type), Proc_priv FROM mysql.procs_priv
                 WHERE {own} ORDER BY Db, Routine_name LIMIT {limit}"
            ),
            None,
        ),
    ] {
        let mut read = rows(client, &sql).await?;
        found.limit(&mut read);
        for row in read {
            let mut row = Cells::new(row);
            let path = vec![row.text(), row.text()];
            let detail = row.cell().map(|detail| format!(", {detail}"));
            let privileges = row.text().split(',').map(privilege).collect();
            found.rights.push(split(privileges, || Right {
                on: format!("{}{}", path.join("."), detail.unwrap_or_default()),
                scope: what,
                path: if what.is_some() { path } else { vec![] },
                ..Right::default()
            }));
        }
    }
    Ok(found)
}

/// The right to give is among the others.
fn split(mut privileges: Vec<String>, right: impl FnOnce() -> Right) -> Right {
    let all = privileges.len();
    privileges.retain(|name| name != "GRANT");
    Right {
        grantable: privileges.len() < all,
        privileges,
        ..right()
    }
}

/// `password` comes with its quotes.
fn write(
    change: &Change,
    account: Option<&Account>,
    password: &str,
    mariadb: bool,
) -> Result<String> {
    let name = |who: &Who| match (who.kind, &who.place) {
        (AccountKind::Role, None) => quote(&who.name),
        _ => format!("{}@{}", quote(&who.name), quote(host_of(who, mariadb))),
    };
    let identified = match mariadb {
        true => format!("IDENTIFIED VIA mysql_native_password USING {password}"),
        false => format!("IDENTIFIED BY {password}"),
    };
    let on = |scope: &str, database: &dyn Fn(&str) -> String, path: &[String]| {
        Ok(match (scope, path) {
            ("server", []) => "*.*".into(),
            ("database", [name]) => format!("{}.*", quote(&database(name))),
            ("table", [name, table]) => format!("{}.{}", quote(name), quote(table)),
            _ => return Err(Error::Unsupported("choose what it is on".into())),
        })
    };
    Ok(match change {
        Change::Create { who, .. } if who.kind == AccountKind::Role => {
            format!("CREATE ROLE {}", name(who))
        }
        Change::Create { who, .. } => format!("CREATE USER {} {identified}", name(who)),
        Change::Password { who, .. } => format!("ALTER USER {} {identified}", name(who)),
        Change::Drop { who } if who.kind == AccountKind::Role => {
            format!("DROP ROLE {}", name(who))
        }
        Change::Drop { who } => format!("DROP USER {}", name(who)),
        Change::Join { who, role } => format!("GRANT {} TO {}", name(role), name(who)),
        Change::Leave { who, role } => format!("REVOKE {} FROM {}", name(role), name(who)),
        Change::Wake { who, role } if mariadb => {
            format!("SET DEFAULT ROLE {} FOR {}", name(role), name(who))
        }
        Change::Wake { who, role } => {
            // The statement replaces the whole list.
            let known = account.into_iter().flat_map(|account| &account.roles);
            let awake = known.filter(|known| !known.asleep && known.role != *role);
            let mut roles: Vec<_> = awake.map(|known| name(&known.role)).collect();
            roles.push(name(role));
            format!("SET DEFAULT ROLE {} TO {}", roles.join(", "), name(who))
        }
        Change::Grant {
            who,
            scope,
            path,
            privileges,
        } => {
            // There, `_` and `%` stand for any letters: `my_db` would also give `my-db`.
            let exact = |name: &str| name.replace('_', "\\_").replace('%', "\\%");
            format!(
                "GRANT {} ON {} TO {}",
                privileges.join(", "),
                on(scope, &exact, path)?,
                name(who)
            )
        }
        Change::Revoke {
            who,
            scope,
            path,
            privileges,
        } => {
            // As the server keeps it, which is how `rights` gave it.
            let kept = |name: &str| name.to_owned();
            format!(
                "REVOKE {} ON {} FROM {}",
                privileges.join(", "),
                on(scope, &kept, path)?,
                name(who)
            )
        }
    })
}

pub async fn plan(
    client: &mut Client,
    change: &Change,
    account: Option<&Account>,
    mariadb: bool,
    encrypted: bool,
) -> Result<Planned> {
    if !mariadb && matches!(change, Change::Grant { scope, .. } if scope == "database") {
        let partial = rows(client, "SELECT @@partial_revokes").await?;
        if partial.first().and_then(|row| row.first()?.as_deref()) == Some("1") {
            return Err(Error::Unsupported("This server has partial_revokes on, and Rowdeo does not write rights on a whole database there: give them on its tables.".into()));
        }
    }
    let mut notes: Vec<&'static str> = match change {
        Change::Create { who, .. } if who.kind == AccountKind::Role => vec![],
        Change::Create { .. } | Change::Password { .. } if mariadb => vec![
            "MariaDB would write the password as it is in its logs: it gets the hash of mysql_native_password instead, made by Rowdeo. It cannot check that the password is strong, and may write the hash in its logs.",
        ],
        Change::Create { .. } | Change::Password { .. } => {
            vec!["The server gets the password itself, and hides it in its logs."]
        }
        Change::Drop { .. } => vec![
            "Its rights go with it. Its open sessions go on. Views and routines that run in its name stop working.",
        ],
        Change::Join { who, .. } if who.kind == AccountKind::User => {
            vec!["The role does nothing until it is active: use Make Active after this."]
        }
        Change::Wake { .. } if mariadb => {
            vec!["MariaDB only starts with one role: this one takes the place of the other."]
        }
        Change::Revoke { .. } => {
            vec!["It may still have this right through a role, or on something larger."]
        }
        _ => vec![],
    };
    if change.password().is_some() && !encrypted && !mariadb {
        notes.push(
            "This connection is not encrypted: whoever is on the network can read the password.",
        );
    }
    let sql = write(change, account, &format!("'{HIDDEN}'"), mariadb)?;
    Ok(Planned::new(sql, &notes))
}

fn native_hash(password: &str) -> String {
    let once = digest(&SHA1_FOR_LEGACY_USE_ONLY, password.as_bytes());
    let twice = digest(&SHA1_FOR_LEGACY_USE_ONLY, once.as_ref());
    twice.as_ref().iter().fold("*".into(), |mut text, byte| {
        let _ = write!(text, "{byte:02X}");
        text
    })
}

pub fn statement(change: &Change, account: Option<&Account>, mariadb: bool) -> Result<String> {
    let password = change.password().map(|password| match mariadb {
        true => format!("'{}'", native_hash(password.expose())),
        false => literal(&Some(password.expose().into())),
    });
    write(change, account, &password.unwrap_or_default(), mariadb)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hashes_like_the_server() {
        assert_eq!(
            native_hash("password"),
            "*2470C0C06DEE42FD1618BB99005ADCA2EC9D1E19"
        );
    }
}
