//! Roles, who is in which, and what each may do. A role that can log in is shown as a user.

use postgres_protocol::password::scram_sha_256;
use rowdeo_core::{
    Error, NodeKind, Planned, Result,
    access::{
        Access, Account, AccountKind, Accounts, Cells, Change, HIDDEN, MOST_RIGHTS, Maker,
        Membership, Password, Right, Rights, Scope, Who,
    },
};
use tokio_postgres::Client;

use crate::{activity::rows, edit::literal, quote};

const ALL: &[AccountKind] = &[AccountKind::User, AccountKind::Role, AccountKind::Everyone];

const ON_TABLES: &[&str] = &[
    "SELECT",
    "INSERT",
    "UPDATE",
    "DELETE",
    "TRUNCATE",
    "REFERENCES",
    "TRIGGER",
];

pub const ACCESS: Access = Access {
    wakes: false,
    makers: &[
        Maker {
            kind: AccountKind::User,
            password: Password::Optional,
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
            to: ALL,
            privileges: ON_TABLES,
        },
        Scope {
            name: "tables",
            label: "All the tables and views that a schema has now",
            at: &[NodeKind::Schema],
            to: ALL,
            privileges: ON_TABLES,
        },
        Scope {
            name: "schema",
            label: "A schema",
            at: &[NodeKind::Schema],
            to: ALL,
            privileges: &["USAGE", "CREATE"],
        },
        Scope {
            name: "database",
            label: "A database",
            at: &[NodeKind::Database],
            to: ALL,
            privileges: &["CONNECT", "CREATE", "TEMPORARY"],
        },
    ],
};

/// `inherit_option` only exists since PostgreSQL 16.
const ROLES: &str = "SELECT r.rolname, r.rolcanlogin::text, r.rolsuper::text, r.rolcreatedb::text,
        r.rolcreaterole::text, r.rolreplication::text, r.rolbypassrls::text,
        CASE WHEN r.rolconnlimit >= 0 THEN r.rolconnlimit::text END,
        CASE WHEN r.rolvaliduntil < 'infinity' THEN r.rolvaliduntil::text END,
        (r.oid < 16384 AND r.rolname LIKE 'pg\\_%')::text, (r.rolname = current_user)::text
    FROM pg_catalog.pg_roles r ORDER BY r.rolname";

const MEMBERS: &str = "SELECT u.rolname, r.rolname, r.rolcanlogin::text, m.admin_option::text,
        coalesce(to_jsonb(m)->>'inherit_option', u.rolinherit::text)
    FROM pg_catalog.pg_auth_members m
    JOIN pg_catalog.pg_roles u ON u.oid = m.member
    JOIN pg_catalog.pg_roles r ON r.oid = m.roleid
    ORDER BY u.rolname, r.rolname";

/// The role is `0` for everyone. An owner has every right on what it owns: these are left out.
fn rights_of(role: &str) -> String {
    let acl = |list: &str, kind: &str, owner: &str| {
        format!(
            "CROSS JOIN LATERAL aclexplode(coalesce({list}, acldefault({kind}, {owner}))) a
             WHERE a.grantee = {role} AND a.grantee <> {owner}"
        )
    };
    let own = "n.nspname !~ '^pg_' AND n.nspname <> 'information_schema'";
    format!(
        "SELECT kind, a, b, c, privilege_type, is_grantable, detail FROM (
        SELECT 1 AS rank, 'database' AS kind, d.datname::text AS a, NULL::text AS b, NULL::text AS c,
            a.privilege_type, a.is_grantable::text AS is_grantable, NULL::text AS detail
        FROM pg_catalog.pg_database d {database} AND NOT d.datistemplate
        UNION ALL
        SELECT 2, 'schema', current_database(), n.nspname, NULL, a.privilege_type, a.is_grantable::text, NULL
        FROM pg_catalog.pg_namespace n {schema} AND {own}
        UNION ALL
        SELECT 3, CASE c.relkind WHEN 'S' THEN 'sequence' ELSE 'table' END,
            current_database(), n.nspname, c.relname, a.privilege_type, a.is_grantable::text, NULL
        FROM pg_catalog.pg_class c JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace
        {table} AND {own} AND c.relkind IN ('r', 'p', 'v', 'm', 'f', 'S')
        UNION ALL
        SELECT 4, 'column', current_database(), n.nspname, c.relname, a.privilege_type,
            a.is_grantable::text, t.attname
        FROM pg_catalog.pg_attribute t JOIN pg_catalog.pg_class c ON c.oid = t.attrelid
        JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace
        CROSS JOIN LATERAL aclexplode(t.attacl) a WHERE a.grantee = {role} AND {own}
        UNION ALL
        SELECT 5, 'routine', current_database(), n.nspname, p.oid::regprocedure::text,
            a.privilege_type, a.is_grantable::text, NULL
        FROM pg_catalog.pg_proc p JOIN pg_catalog.pg_namespace n ON n.oid = p.pronamespace
        {routine} AND {own}
        ) r ORDER BY rank, a, b, c, detail, privilege_type LIMIT {limit}",
        database = acl("d.datacl", "'d'", "d.datdba"),
        schema = acl("n.nspacl", "'n'", "n.nspowner"),
        table = acl(
            "c.relacl",
            "(CASE c.relkind WHEN 'S' THEN 's' ELSE 'r' END)::\"char\"",
            "c.relowner"
        ),
        routine = acl("p.proacl", "'f'", "p.proowner"),
        limit = MOST_RIGHTS + 1,
    )
}

fn kind(logs_in: bool) -> AccountKind {
    match logs_in {
        true => AccountKind::User,
        false => AccountKind::Role,
    }
}

pub async fn accounts(client: &Client) -> Result<Accounts> {
    let mut accounts: Vec<Account> = vec![Account::new(Who::new(
        AccountKind::Everyone,
        "PUBLIC",
        None,
    ))];
    accounts[0]
        .facts
        .push("All the roles, those to come too".into());
    for row in rows(client, ROLES).await? {
        let mut row = Cells::new(row);
        let name = row.text();
        let mut account = Account::new(Who::new(kind(row.yes()), name, None));
        for fact in [
            "Superuser: no right stops it",
            "Makes databases",
            "Makes roles",
            "Replicates",
            "Reads past row security",
        ] {
            if row.yes() {
                account.facts.push(fact.into());
            }
        }
        if let Some(limit) = row.cell() {
            account.facts.push(format!("{limit} connections at most"));
        }
        if let Some(until) = row.cell() {
            account.facts.push(format!("Its password ends on {until}"));
        }
        if row.yes() {
            account.fixed = Some("PostgreSQL made this role: it cannot be changed.");
        }
        account.me = row.yes();
        accounts.push(account);
    }
    for row in rows(client, MEMBERS).await? {
        let mut row = Cells::new(row);
        let member = row.text();
        let name = row.text();
        let role = Who::new(kind(row.yes()), name, None);
        let (admin, inherits) = (row.yes(), row.yes());
        let is_it = |a: &&mut Account| a.who.name == member && a.who.kind != AccountKind::Everyone;
        if let Some(account) = accounts.iter_mut().find(is_it) {
            // The same one can be given by several roles.
            if account.roles.iter().any(|known| known.role == role) {
                continue;
            }
            account.roles.push(Membership {
                role,
                asleep: !inherits,
                detail: admin.then(|| "can add others".into()),
            });
        }
    }
    let notes = vec![
        "Rights are those of this database only. What a role owns, it may do all with: that is not listed.".into(),
    ];
    Ok(Accounts { accounts, notes })
}

pub async fn rights(client: &Client, who: &Who) -> Result<Rights> {
    let role = match who.kind {
        AccountKind::Everyone => "0::oid".into(),
        _ => format!(
            "(SELECT oid FROM pg_catalog.pg_roles WHERE rolname = {})",
            literal(&Some(who.name.clone()))
        ),
    };
    let mut found = Rights::default();
    let mut read = rows(client, &rights_of(&role)).await?;
    found.limit(&mut read);
    for row in read {
        let mut row = Cells::new(row);
        let what = row.text();
        let path: Vec<_> = [row.cell(), row.cell(), row.cell()]
            .into_iter()
            .flatten()
            .collect();
        let privilege = row.text();
        let grantable = row.yes();
        let detail = row.cell();
        let scope = ["database", "schema", "table"]
            .into_iter()
            .find(|&known| known == what);
        let on = match (&*what, &*path) {
            ("database", [name]) => format!("Database {name}"),
            ("schema", [_, name]) => format!("Schema {name}"),
            ("routine", [_, _, name]) => format!("Routine {name}"),
            ("sequence", [_, schema, name]) => format!("Sequence {schema}.{name}"),
            (_, [_, schema, name]) => match detail {
                Some(column) => format!("{schema}.{name}, column {column}"),
                None => format!("{schema}.{name}"),
            },
            _ => path.join("."),
        };
        found.add(Right {
            privileges: vec![privilege],
            on,
            scope,
            path: if scope.is_some() { path } else { vec![] },
            grantable,
            denied: false,
        });
    }
    Ok(found)
}

/// `password` is what stands for it.
fn write(change: &Change, password: &str) -> Result<String> {
    let name = |who: &Who| match who.kind {
        AccountKind::Everyone => "PUBLIC".into(),
        _ => quote(&who.name),
    };
    let on = |scope: &str, path: &[String]| {
        Ok(match (scope, path) {
            ("database", [name]) => format!("DATABASE {}", quote(name)),
            ("schema", [_, name]) => format!("SCHEMA {}", quote(name)),
            ("tables", [_, name]) => format!("ALL TABLES IN SCHEMA {}", quote(name)),
            ("table", [_, schema, name]) => format!("TABLE {}.{}", quote(schema), quote(name)),
            _ => return Err(Error::Unsupported("choose what it is on".into())),
        })
    };
    Ok(match change {
        Change::Create {
            who,
            password: None,
        } => {
            let login = match who.kind {
                AccountKind::User => "LOGIN",
                _ => "NOLOGIN",
            };
            format!("CREATE ROLE {} {login}", name(who))
        }
        Change::Create { who, .. } => {
            format!("CREATE ROLE {} LOGIN PASSWORD '{password}'", name(who))
        }
        Change::Password { who, .. } => format!("ALTER ROLE {} PASSWORD '{password}'", name(who)),
        Change::Drop { who } => format!("DROP ROLE {}", name(who)),
        Change::Join { who, role } => format!("GRANT {} TO {}", name(role), name(who)),
        Change::Leave { who, role } => format!("REVOKE {} FROM {}", name(role), name(who)),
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

/// Before PostgreSQL 10, the server takes a verifier for the password itself, without an error.
pub async fn check_password(client: &Client, change: &Change) -> Result<()> {
    if change.password().is_none() {
        return Ok(());
    }
    let version = "SELECT current_setting('server_version_num')::int";
    let row = client.query_one(version, &[]).await.map_err(crate::error)?;
    knows_scram(row.try_get(0).map_err(crate::error)?)
}

fn knows_scram(version: i32) -> Result<()> {
    match version {
        100_000.. => Ok(()),
        _ => Err(Error::Unsupported(
            "Before PostgreSQL 10, a server only takes the password itself, which its logs may show: Rowdeo does not send it.".into(),
        )),
    }
}

/// `here` is the only database whose rights are shown.
pub fn plan(change: &Change, here: &str) -> Result<Planned> {
    if let Change::Grant { scope, path, .. } | Change::Revoke { scope, path, .. } = change
        && scope != "database"
        && path.first().is_none_or(|database| database != here)
    {
        return Err(Error::Unsupported(format!(
            "This page is about the database {here}: connect to the other one to change its rights."
        )));
    }
    const VERIFIER: &str = "The server gets a verifier made by Rowdeo, never the password. It cannot check that the password is strong, and may write the verifier in its logs.";
    let notes: &[_] = match change {
        Change::Create {
            password: Some(_), ..
        }
        | Change::Password { .. } => &[VERIFIER],
        Change::Create { .. } => &["It has no right yet, but those of PUBLIC."],
        Change::Drop { .. } => &[
            "PostgreSQL refuses while it owns something or has a right somewhere, in any database.",
        ],
        Change::Grant { scope, .. } if scope == "tables" => &[
            "Tables made later are not in it.",
            "It also needs USAGE on the schema.",
        ],
        Change::Grant { scope, .. } if scope == "table" => &["It also needs USAGE on the schema."],
        Change::Revoke { .. } => &[
            "It may still have this right through a role, or through PUBLIC.",
            "PostgreSQL refuses if it gave this right to others.",
        ],
        _ => &[],
    };
    Ok(Planned::new(write(change, HIDDEN)?, notes))
}

/// The server would write a password as it is in its logs, and in the statistics of statements.
pub fn statement(change: &Change) -> Result<String> {
    let password = change
        .password()
        .map(|p| scram_sha_256(p.expose().as_bytes()));
    write(change, &password.unwrap_or_default())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_old_server_never_gets_a_verifier() {
        assert!(knows_scram(90_624).is_err());
        assert!(knows_scram(100_000).is_ok());
        assert!(knows_scram(180_001).is_ok());
    }
}
