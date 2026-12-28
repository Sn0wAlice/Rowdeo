//! Logins open the server, users belong to one database: this one. Each side has its own roles.

use rowdeo_core::{
    Cell, Error, NodeKind, Planned, Result,
    access::{
        Access, Account, AccountKind, Accounts, Cells, Change, HIDDEN, MOST_RIGHTS, Maker,
        Membership, Password, Right, Rights, Scope, Who,
    },
};

use crate::{client::Client, quote};

const HERE: &[AccountKind] = &[AccountKind::User, AccountKind::Role, AccountKind::Everyone];

const ON_TABLES: &[&str] = &[
    "SELECT",
    "INSERT",
    "UPDATE",
    "DELETE",
    "REFERENCES",
    "ALTER",
    "CONTROL",
    "VIEW DEFINITION",
];

pub const ACCESS: Access = Access {
    wakes: false,
    makers: &[
        Maker {
            kind: AccountKind::Login,
            password: Password::Required,
            place: None,
        },
        Maker {
            kind: AccountKind::User,
            password: Password::None,
            place: Some(("The login that this user is for", "")),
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
            to: HERE,
            privileges: ON_TABLES,
        },
        Scope {
            name: "schema",
            label: "A schema, with all that it will ever hold",
            at: &[NodeKind::Schema],
            to: HERE,
            privileges: &[
                "SELECT",
                "INSERT",
                "UPDATE",
                "DELETE",
                "EXECUTE",
                "REFERENCES",
                "ALTER",
                "CONTROL",
                "VIEW DEFINITION",
            ],
        },
        Scope {
            name: "database",
            label: "This database",
            at: &[NodeKind::Database],
            to: HERE,
            privileges: &[
                "CONNECT",
                "SELECT",
                "INSERT",
                "UPDATE",
                "DELETE",
                "EXECUTE",
                "CREATE TABLE",
                "CREATE VIEW",
                "CREATE PROCEDURE",
                "CREATE FUNCTION",
                "CREATE SCHEMA",
                "ALTER",
                "CONTROL",
                "SHOWPLAN",
                "VIEW DEFINITION",
                "VIEW DATABASE STATE",
            ],
        },
        Scope {
            name: "server",
            label: "The whole server",
            at: &[],
            to: &[AccountKind::Login, AccountKind::ServerRole],
            privileges: &[
                "CONNECT SQL",
                "CONNECT ANY DATABASE",
                "SELECT ALL USER SECURABLES",
                "VIEW ANY DATABASE",
                "VIEW ANY DEFINITION",
                "VIEW SERVER STATE",
                "CREATE ANY DATABASE",
                "ALTER ANY DATABASE",
                "ALTER ANY LOGIN",
                "ALTER ANY CONNECTION",
            ],
        },
    ],
};

/// Certificates and keys also sign code, and are no accounts.
const ACCOUNTS: &str = "SELECT CASE p.type WHEN 'R' THEN 'serverRole' ELSE 'login' END, p.name,
        LOWER(REPLACE(p.type_desc, '_', ' ')), CONVERT(varchar(1), p.is_disabled), NULL,
        CONVERT(varchar(1), CASE WHEN p.is_fixed_role = 1 OR p.name = 'public' OR p.name LIKE '##%'
            OR p.sid = 0x01 THEN 1 ELSE 0 END),
        CONVERT(varchar(1), CASE WHEN p.sid = SUSER_SID() THEN 1 ELSE 0 END)
    FROM sys.server_principals p WHERE p.type IN ('S', 'U', 'G', 'E', 'X', 'R')
    UNION ALL
    SELECT CASE WHEN p.name = 'public' THEN 'everyone' WHEN p.type = 'R' THEN 'role' ELSE 'user' END,
        p.name, CASE p.authentication_type WHEN 2 THEN 'has its own password' END, '0', l.name,
        CONVERT(varchar(1), CASE WHEN p.is_fixed_role = 1 OR p.principal_id < 5 AND p.principal_id > 0
            THEN 1 ELSE 0 END),
        CONVERT(varchar(1), CASE WHEN p.principal_id = DATABASE_PRINCIPAL_ID() THEN 1 ELSE 0 END)
    FROM sys.database_principals p LEFT JOIN sys.server_principals l ON l.sid = p.sid
    WHERE p.type IN ('S', 'U', 'G', 'E', 'X', 'R')
    ORDER BY 1, 2";

const MEMBERS: &str = "SELECT CASE m.type WHEN 'R' THEN 'serverRole' ELSE 'login' END, m.name,
        'serverRole', r.name
    FROM sys.server_role_members x
    JOIN sys.server_principals m ON m.principal_id = x.member_principal_id
    JOIN sys.server_principals r ON r.principal_id = x.role_principal_id
    UNION ALL
    SELECT CASE m.type WHEN 'R' THEN 'role' ELSE 'user' END, m.name, 'role', r.name
    FROM sys.database_role_members x
    JOIN sys.database_principals m ON m.principal_id = x.member_principal_id
    JOIN sys.database_principals r ON r.principal_id = x.role_principal_id
    ORDER BY 2, 4";

const ON_SERVER: &str = "SELECT TOP (@P2) p.permission_name, p.state,
        CASE p.class WHEN 100 THEN 'server' ELSE LOWER(REPLACE(p.class_desc, '_', ' ')) END,
        NULL, NULL, CASE WHEN p.class <> 100 THEN CONVERT(varchar(20), p.major_id) END, NULL
    FROM sys.server_permissions p JOIN sys.server_principals g
        ON g.principal_id = p.grantee_principal_id
    WHERE g.name = @P1 ORDER BY p.class DESC, p.major_id, p.permission_name";

const ON_DATABASE: &str = "SELECT TOP (@P2) p.permission_name, p.state,
        CASE WHEN p.class = 0 THEN 'database' WHEN p.class = 3 THEN 'schema'
            WHEN p.class = 1 AND p.minor_id = 0 AND o.type IN ('U', 'V') THEN 'table'
            WHEN p.class = 1 THEN LOWER(REPLACE(o.type_desc, '_', ' '))
            ELSE LOWER(REPLACE(p.class_desc, '_', ' ')) END,
        DB_NAME(), CASE p.class WHEN 1 THEN OBJECT_SCHEMA_NAME(p.major_id) WHEN 3 THEN SCHEMA_NAME(p.major_id) END,
        CASE p.class WHEN 1 THEN o.name WHEN 0 THEN NULL WHEN 3 THEN NULL
            ELSE CONVERT(varchar(20), p.major_id) END,
        COL_NAME(CASE p.class WHEN 1 THEN p.major_id END, NULLIF(p.minor_id, 0))
    FROM sys.database_permissions p JOIN sys.database_principals g
        ON g.principal_id = p.grantee_principal_id
    LEFT JOIN sys.all_objects o ON p.class = 1 AND o.object_id = p.major_id
    WHERE g.name = @P1 AND p.major_id >= 0
    ORDER BY p.class, 5, 6, 7, p.permission_name";

fn kind(name: &str) -> AccountKind {
    match name {
        "login" => AccountKind::Login,
        "serverRole" => AccountKind::ServerRole,
        "role" => AccountKind::Role,
        "everyone" => AccountKind::Everyone,
        _ => AccountKind::User,
    }
}

async fn cells(client: &mut Client, sql: &str, values: &[Cell]) -> Result<Vec<Cells>> {
    let rows = client.run(sql, values).await?.into_iter();
    Ok(rows.map(Cells::new).collect())
}

pub async fn accounts(client: &mut Client) -> Result<Accounts> {
    let mut accounts: Vec<Account> = vec![];
    for mut row in cells(client, ACCOUNTS, &[]).await? {
        let kind = kind(&row.text());
        let mut account = Account::new(Who::new(kind, row.text(), None));
        let what = row.cell();
        if kind != AccountKind::ServerRole {
            account.facts.extend(what);
        }
        if kind == AccountKind::Everyone {
            account
                .facts
                .push("All the users of this database, those to come too".into());
        }
        if row.yes() {
            account.facts.push("Disabled".into());
        }
        let login = row.cell();
        account
            .facts
            .extend(login.map(|login| format!("For the login {login}")));
        if row.yes() {
            account.fixed = Some("SQL Server made this one: it cannot be changed.");
        }
        account.me = row.yes();
        accounts.push(account);
    }
    for mut row in cells(client, MEMBERS, &[]).await? {
        let member = Who::new(kind(&row.text()), row.text(), None);
        let role = Who::new(kind(&row.text()), row.text(), None);
        if let Some(account) = accounts.iter_mut().find(|account| account.who == member) {
            account.roles.push(Membership {
                role,
                asleep: false,
                detail: None,
            });
        }
    }
    let notes = vec![
        "Logins open the server. Users and roles are those of this database only.".into(),
        "SQL Server only shows what your account may see.".into(),
    ];
    Ok(Accounts { accounts, notes })
}

pub async fn rights(client: &mut Client, who: &Who) -> Result<Rights> {
    let sql = match who.kind {
        AccountKind::Login | AccountKind::ServerRole => ON_SERVER,
        _ => ON_DATABASE,
    };
    let values = [Some(who.name.clone()), Some((MOST_RIGHTS + 1).to_string())];
    let sql = sql.replace("(@P2)", "(CONVERT(int, @P2))");
    let mut found = Rights::default();
    let mut read = cells(client, &sql, &values).await?;
    found.limit(&mut read);
    for mut row in read {
        let (privilege, state, what) = (row.text(), row.text(), row.text());
        let path: Vec<_> = [row.cell(), row.cell(), row.cell()]
            .into_iter()
            .flatten()
            .collect();
        let column = row.cell();
        let scope = ["server", "database", "schema", "table"]
            .into_iter()
            .find(|&scope| scope == what);
        let on = match (scope, &*path) {
            (Some("server"), _) => "The whole server".into(),
            (Some("database"), [name]) => format!("Database {name}"),
            (Some("schema"), [_, name]) => format!("Schema {name}"),
            (_, [_, schema, name]) => match column {
                Some(column) => format!("{schema}.{name}, column {column}"),
                None if scope.is_some() => format!("{schema}.{name}"),
                None => format!("{schema}.{name}, {what}"),
            },
            _ => format!("{what} {}", path.last().map_or("", String::as_str)),
        };
        found.add(Right {
            privileges: vec![privilege],
            on,
            scope,
            path: if scope.is_some() { path } else { vec![] },
            grantable: state.trim() == "W",
            denied: state.trim() == "D",
        });
    }
    Ok(found)
}

/// `password` comes with its quotes.
fn write(change: &Change, password: &str) -> Result<String> {
    let name = |who: &Who| quote(&who.name);
    let what = |who: &Who| match who.kind {
        AccountKind::Login => "LOGIN",
        AccountKind::ServerRole => "SERVER ROLE",
        AccountKind::User => "USER",
        AccountKind::Role | AccountKind::Everyone => "ROLE",
    };
    let on = |scope: &str, path: &[String]| {
        Ok(match (scope, path) {
            ("server", []) => String::new(),
            ("database", [name]) => format!(" ON DATABASE::{}", quote(name)),
            ("schema", [_, name]) => format!(" ON SCHEMA::{}", quote(name)),
            ("table", [_, schema, name]) => {
                format!(" ON OBJECT::{}.{}", quote(schema), quote(name))
            }
            _ => return Err(Error::Unsupported("choose what it is on".into())),
        })
    };
    Ok(match change {
        Change::Create { who, .. } if who.kind == AccountKind::Login => {
            format!("CREATE LOGIN {} WITH PASSWORD = {password}", name(who))
        }
        Change::Create { who, .. } if who.kind == AccountKind::User => {
            let login = who.place.as_deref().unwrap_or(&who.name);
            format!("CREATE USER {} FOR LOGIN {}", name(who), quote(login))
        }
        Change::Create { who, .. } => format!("CREATE {} {}", what(who), name(who)),
        Change::Password { who, .. } => {
            format!("ALTER LOGIN {} WITH PASSWORD = {password}", name(who))
        }
        Change::Drop { who } => format!("DROP {} {}", what(who), name(who)),
        Change::Join { who, role } => {
            format!(
                "ALTER {} {} ADD MEMBER {}",
                what(role),
                name(role),
                name(who)
            )
        }
        Change::Leave { who, role } => {
            format!(
                "ALTER {} {} DROP MEMBER {}",
                what(role),
                name(role),
                name(who)
            )
        }
        Change::Wake { .. } => {
            return Err(Error::Unsupported(
                "Rowdeo cannot do this on this database".into(),
            ));
        }
        Change::Grant {
            who,
            scope,
            path,
            privileges,
        } => format!(
            "GRANT {}{} TO {}",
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
            "REVOKE {}{} FROM {}",
            privileges.join(", "),
            on(scope, path)?,
            name(who)
        ),
    })
}

pub fn plan(change: &Change, here: &str, encrypted: bool) -> Result<Planned> {
    if let Change::Grant { path, .. } | Change::Revoke { path, .. } = change
        && path.first().is_some_and(|database| database != here)
    {
        return Err(Error::Unsupported(format!(
            "This page is about the database {here}: connect to the other one to change its rights."
        )));
    }
    let mut notes: Vec<&'static str> = match change {
        Change::Create { who, .. } if who.kind == AccountKind::Login => {
            vec!["A login only opens the server: a database needs a user for it."]
        }
        Change::Drop { who } if who.kind == AccountKind::Login => {
            vec![
                "Its users stay in their databases, without a login. SQL Server refuses while it is connected.",
            ]
        }
        Change::Drop { who } if who.kind == AccountKind::User => {
            vec!["Its rights go with it. Its login stays."]
        }
        Change::Drop { .. } => vec!["SQL Server refuses while it has members."],
        Change::Grant { .. } => vec!["If it was forbidden to this one, it is not any more."],
        Change::Revoke { .. } => {
            vec!["It may still have this right through a role, or on something larger."]
        }
        _ => vec![],
    };
    if change.password().is_some() {
        notes.push("The server gets the password itself, and hides it in its traces.");
        if !encrypted {
            notes.push(
                "This connection is not encrypted: whoever is on the network can read the password.",
            );
        }
    }
    Ok(Planned::new(
        write(change, &format!("N'{HIDDEN}'"))?,
        &notes,
    ))
}

/// Always in a batch of its own: SQL Server hides a password in its traces there, and shows it when
/// the statement goes through `sp_executesql`, as `Client::run` does.
pub async fn run(client: &mut Client, change: &Change) -> Result<()> {
    let password = change
        .password()
        .map(|password| format!("N'{}'", password.expose().replace('\'', "''")));
    client.execute("SET LOCK_TIMEOUT 10000").await?;
    client
        .execute(&write(change, &password.unwrap_or_default())?)
        .await
}
