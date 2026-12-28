//! Users, roles, who is in which, and what each may do. Those of a configuration file are only
//! shown: no statement changes them.

use nativeclick::Client;
use rowdeo_core::{
    Error, NodeKind, Planned, Result,
    access::{
        Access, Account, AccountKind, Accounts, Cells, Change, HIDDEN, MOST_RIGHTS, Maker,
        Membership, Password, Right, Rights, Scope, Who,
    },
};

use crate::{edit::literal, introspect::rows, quote};

const BOTH: &[AccountKind] = &[AccountKind::User, AccountKind::Role];

const ON_TABLES: &[&str] = &[
    "SELECT",
    "INSERT",
    "ALTER UPDATE",
    "ALTER DELETE",
    "ALTER TABLE",
    "TRUNCATE",
    "OPTIMIZE",
    "SHOW",
    "CREATE TABLE",
    "DROP TABLE",
    "CREATE VIEW",
    "DROP VIEW",
];

pub const ACCESS: Access = Access {
    wakes: true,
    makers: &[
        Maker {
            kind: AccountKind::User,
            password: Password::Required,
            place: None,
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
            at: &[NodeKind::Table, NodeKind::View, NodeKind::MaterializedView],
            to: BOTH,
            privileges: ON_TABLES,
        },
        Scope {
            name: "database",
            label: "A database",
            at: &[NodeKind::Database],
            to: BOTH,
            privileges: ON_TABLES,
        },
        Scope {
            name: "server",
            label: "The whole server",
            at: &[],
            to: BOTH,
            privileges: &[
                "SELECT",
                "INSERT",
                "ALTER",
                "CREATE",
                "DROP",
                "TRUNCATE",
                "OPTIMIZE",
                "SHOW",
                "KILL QUERY",
                "SYSTEM",
                "ACCESS MANAGEMENT",
            ],
        },
    ],
};

/// A replicated storage is written like a local one.
const USERS: &str =
    "SELECT * FROM (SELECT 'user' AS kind, name, storage NOT IN ('users_xml', 'users.xml') AS changes,
        arrayStringConcat(arrayMap(t -> toString(t), auth_type), ', ') AS auth,
        arrayStringConcat(arrayConcat(arrayFilter(ip -> ip != '::/0', host_ip), host_names,
            host_names_regexp, host_names_like), ', ') AS hosts,
        name = currentUser() AS me
    FROM system.users
    UNION ALL SELECT 'role', name, storage NOT IN ('users_xml', 'users.xml'), '', '', 0
    FROM system.roles) ORDER BY kind DESC, name";

const MEMBERS: &str = "SELECT ifNull(user_name, '') AS u, ifNull(role_name, '') AS r,
        granted_role_name, granted_role_is_default OR user_name IS NULL AS awake, with_admin_option
    FROM system.role_grants ORDER BY granted_role_name";

async fn cells(client: &Client, sql: &str) -> Result<Vec<Cells>> {
    let rows = rows(client, sql).await?.into_iter();
    Ok(rows
        .map(|row| Cells::new(row.into_iter().map(Some).collect()))
        .collect())
}

pub async fn accounts(client: &Client) -> Result<Accounts> {
    let mut accounts: Vec<Account> = vec![];
    for mut row in cells(client, USERS).await? {
        let kind = match &*row.text() {
            "user" => AccountKind::User,
            _ => AccountKind::Role,
        };
        let mut account = Account::new(Who::new(kind, row.text(), None));
        if !row.yes() {
            account.fixed =
                Some("It comes from a configuration file of the server: change it there.");
        }
        match row.cell() {
            Some(auth) if auth.contains("no_password") => {
                account.facts.push("No password: anybody can use it".into())
            }
            Some(auth) => account.facts.push(format!("Logs in with {auth}")),
            None => {}
        }
        if let Some(hosts) = row.cell() {
            account.facts.push(format!("Only from {hosts}"));
        }
        account.me = row.yes();
        accounts.push(account);
    }
    for mut row in cells(client, MEMBERS).await? {
        let (user, member) = (row.cell(), row.text());
        let kind = match user {
            Some(_) => AccountKind::User,
            None => AccountKind::Role,
        };
        let who = Who::new(kind, user.unwrap_or(member), None);
        let role = Who::new(AccountKind::Role, row.text(), None);
        let (awake, admin) = (row.yes(), row.yes());
        if let Some(account) = accounts.iter_mut().find(|account| account.who == who) {
            account.roles.push(Membership {
                role,
                asleep: !awake,
                detail: admin.then(|| "can add others".into()),
            });
        }
    }
    let notes = vec!["On a cluster, these are the accounts of this server only.".into()];
    Ok(Accounts { accounts, notes })
}

pub async fn rights(client: &Client, who: &Who) -> Result<Rights> {
    let column = match who.kind {
        AccountKind::User => "user_name",
        _ => "role_name",
    };
    let sql = format!(
        "SELECT toString(access_type) AS privilege, ifNull(database, '') AS d,
            ifNull(table, '') AS t, ifNull(column, '') AS c, is_partial_revoke, grant_option
         FROM system.grants WHERE {column} = {} ORDER BY d, t, c, privilege LIMIT {}",
        literal(&Some(who.name.clone())),
        MOST_RIGHTS + 1
    );
    let mut found = Rights::default();
    let mut read = cells(client, &sql).await?;
    found.limit(&mut read);
    for mut row in read {
        let privilege = row.text();
        let (database, table, column) = (row.cell(), row.cell(), row.cell());
        let (denied, grantable) = (row.yes(), row.yes());
        let (on, scope, path) = match (database, table, column) {
            (Some(database), Some(table), Some(column)) => {
                (format!("{database}.{table}, column {column}"), None, vec![])
            }
            (Some(database), Some(table), None) => (
                format!("{database}.{table}"),
                Some("table"),
                vec![database, table],
            ),
            (Some(database), ..) => (
                format!("Database {database}"),
                Some("database"),
                vec![database],
            ),
            _ => ("The whole server".into(), Some("server"), vec![]),
        };
        found.add(Right {
            privileges: vec![privilege],
            on,
            // An exception to a larger right: only a new grant ends it.
            scope: scope.filter(|_| !denied),
            path: if denied { vec![] } else { path },
            grantable,
            denied,
        });
    }
    Ok(found)
}

/// `password` comes with its quotes.
fn write(change: &Change, account: Option<&Account>, password: &str) -> Result<String> {
    let name = |who: &Who| quote(&who.name);
    let what = |who: &Who| match who.kind {
        AccountKind::User => "USER",
        _ => "ROLE",
    };
    let on = |scope: &str, path: &[String]| {
        Ok(match (scope, path) {
            ("server", []) => "*.*".into(),
            ("database", [database]) => format!("{}.*", quote(database)),
            ("table", [database, table]) => format!("{}.{}", quote(database), quote(table)),
            _ => return Err(Error::Unsupported("choose what it is on".into())),
        })
    };
    Ok(match change {
        Change::Create {
            who,
            password: None,
        } => format!("CREATE {} {}", what(who), name(who)),
        Change::Create { who, .. } => {
            format!("CREATE USER {} IDENTIFIED BY {password}", name(who))
        }
        Change::Password { who, .. } => {
            format!("ALTER USER {} IDENTIFIED BY {password}", name(who))
        }
        Change::Drop { who } => format!("DROP {} {}", what(who), name(who)),
        Change::Join { who, role } => format!("GRANT {} TO {}", name(role), name(who)),
        Change::Leave { who, role } => format!("REVOKE {} FROM {}", name(role), name(who)),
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
        } => format!(
            "GRANT {} ON {} TO {}",
            privileges.join(", "),
            on(scope, path)?,
            name(who)
        ),
        Change::Revoke {
            who,
            scope,
            path,
            privileges,
        } => format!(
            "REVOKE {} ON {} FROM {}",
            privileges.join(", "),
            on(scope, path)?,
            name(who)
        ),
    })
}

pub fn plan(change: &Change, account: Option<&Account>, encrypted: bool) -> Result<Planned> {
    let mut notes: Vec<&'static str> = match change {
        Change::Create { password: None, .. } => vec![],
        Change::Create { .. } => {
            vec!["The server gets the password itself, and hides it in its logs."]
        }
        Change::Password { .. } => vec![
            "The server gets the password itself, and hides it in its logs.",
            "Any other way in that this user had, such as a certificate or a key, is removed.",
        ],
        Change::Drop { .. } => vec!["Its rights go with it."],
        Change::Revoke { .. } => {
            vec!["It may still have this right through a role."]
        }
        _ => vec![],
    };
    if change.password().is_some() && !encrypted {
        notes.push(
            "This connection is not encrypted: whoever is on the network can read the password.",
        );
    }
    let sql = write(change, account, &format!("'{HIDDEN}'"))?;
    Ok(Planned::new(sql, &notes))
}

pub fn statement(change: &Change, account: Option<&Account>) -> Result<String> {
    let password = change.password().map(|p| literal(&Some(p.expose().into())));
    write(change, account, &password.unwrap_or_default())
}
