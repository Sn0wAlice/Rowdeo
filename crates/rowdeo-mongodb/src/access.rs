//! Users, roles and who is in which. A user has no right of its own, only roles, and both belong to
//! a database.

use std::collections::BTreeSet;

use bson::{Bson, Document, doc};
use rowdeo_core::{
    Error, Planned, Result,
    access::{
        Access, Account, AccountKind, Accounts, Change, HIDDEN, Maker, Membership, Password, Right,
        Rights, Who,
    },
};

use crate::{client::Client, value::quoted, write::outcome};

pub const ACCESS: Access = Access {
    wakes: false,
    makers: &[Maker {
        kind: AccountKind::User,
        password: Password::Required,
        place: Some(("The database it logs in to, usually admin", "admin")),
    }],
    scopes: &[],
};

const BUILT_IN: &str = "MongoDB made this role: it cannot be changed.";

const ADMIN: &str = "admin";

fn place(who: &Who) -> &str {
    who.place.as_deref().unwrap_or(ADMIN)
}

fn named(kind: AccountKind, document: &Document, name: &str) -> Option<Who> {
    let name = document.get_str(name).ok()?;
    let database = document.get_str("db").ok()?;
    Some(Who::new(kind, name, Some(database.into())))
}

fn list<'a>(document: &'a Document, name: &str) -> impl Iterator<Item = &'a Document> {
    let list = document.get_array(name).into_iter().flatten();
    list.filter_map(Bson::as_document)
}

fn account(kind: AccountKind, document: &Document, name: &str) -> Option<Account> {
    let mut account = Account::new(named(kind, document, name)?);
    account.roles = list(document, "roles")
        .filter_map(|role| {
            Some(Membership {
                role: named(AccountKind::Role, role, "role")?,
                asleep: false,
                detail: None,
            })
        })
        .collect();
    let ways: Vec<_> = document
        .get_array("mechanisms")
        .into_iter()
        .flatten()
        .filter_map(Bson::as_str)
        .collect();
    if !ways.is_empty() {
        account
            .facts
            .push(format!("Logs in with {}", ways.join(", ")));
    }
    if document.get_bool("isBuiltin").unwrap_or(false) {
        account.fixed = Some(BUILT_IN);
    }
    Some(account)
}

pub async fn accounts(client: &mut Client) -> Result<Accounts> {
    let everywhere = doc! { "forAllDBs": true };
    let users = client.ask(ADMIN, doc! { "usersInfo": everywhere }).await?;
    let mut accounts: Vec<_> = list(&users, "users")
        .filter_map(|user| account(AccountKind::User, user, "user"))
        .collect();
    let status = client.ask(ADMIN, doc! { "connectionStatus": 1 }).await?;
    if let Ok(info) = status.get_document("authInfo") {
        let me: Vec<_> = list(info, "authenticatedUsers")
            .filter_map(|user| named(AccountKind::User, user, "user"))
            .collect();
        for account in &mut accounts {
            account.me = me.contains(&account.who);
        }
    }

    // ponytail: one command for each database, and one that has roles but no data and no user is not
    // seen. `admin.system.roles` has them all, for those who may read it.
    let databases = doc! { "listDatabases": 1, "nameOnly": true };
    let databases = client.ask(ADMIN, databases).await?;
    let named = list(&databases, "databases").filter_map(|one| one.get_str("name").ok());
    let mut names: BTreeSet<_> = named.map(str::to_owned).collect();
    names.insert(ADMIN.into());
    for account in &accounts {
        names.extend(account.who.place.clone());
        names.extend(
            account
                .roles
                .iter()
                .filter_map(|one| one.role.place.clone()),
        );
    }
    for name in names {
        let roles = doc! { "rolesInfo": 1, "showBuiltinRoles": true };
        let roles = client.ask(&name, roles).await?;
        let roles =
            list(&roles, "roles").filter_map(|role| account(AccountKind::Role, role, "role"));
        // The others are for the servers themselves.
        accounts.extend(roles.filter(|role| !role.who.name.starts_with("__")));
    }
    accounts.sort_by(|a, b| {
        let key = |one: &Account| (one.who.kind == AccountKind::Role, one.who.name.clone());
        (key(a), &a.who.place).cmp(&(key(b), &b.who.place))
    });
    let notes = vec![
        "In MongoDB, a user only has roles: its rights are those of its roles.".into(),
        "The accounts of an external directory are not here.".into(),
    ];
    Ok(Accounts { accounts, notes })
}

pub async fn rights(client: &mut Client, who: &Who) -> Result<Rights> {
    let mut found = Rights::default();
    if who.kind != AccountKind::Role {
        return Ok(found);
    }
    let role = doc! { "role": &who.name, "db": place(who) };
    let command = doc! { "rolesInfo": role, "showPrivileges": true };
    let answer = client.ask(ADMIN, command).await?;
    for role in list(&answer, "roles") {
        for privilege in list(role, "privileges") {
            let Ok(resource) = privilege.get_document("resource") else {
                continue;
            };
            let text = |name: &str| resource.get_str(name).ok();
            let on = match (text("db"), text("collection")) {
                (Some(""), Some("")) => "Every database".into(),
                (Some(""), Some(name)) => format!("{name}, in every database"),
                (Some(database), Some("")) => format!("Database {database}"),
                (Some(database), Some(name)) => format!("{database}.{name}"),
                _ if resource.get_bool("cluster").unwrap_or(false) => "The whole server".into(),
                _ => Bson::from(resource.clone()).to_string(),
            };
            let actions = privilege.get_array("actions").into_iter().flatten();
            found.add(Right {
                privileges: actions
                    .filter_map(Bson::as_str)
                    .map(str::to_owned)
                    .collect(),
                on,
                ..Right::default()
            });
        }
    }
    Ok(found)
}

fn cannot<T>() -> Result<T> {
    Err(Error::Unsupported(
        "Rowdeo cannot do this on this database".into(),
    ))
}

pub fn plan(change: &Change, encrypted: bool) -> Result<Planned> {
    let who = change.who();
    let database = format!("db.getSiblingDB({})", quoted(place(who)));
    let name = quoted(&who.name);
    let is_role = who.kind == AccountKind::Role;
    let to = if is_role { "Role" } else { "User" };
    let one = |role: &Who| {
        format!(
            "[{{ role: {}, db: {} }}]",
            quoted(&role.name),
            quoted(place(role))
        )
    };
    let (call, mut notes): (_, Vec<&'static str>) = match change {
        Change::Create { .. } => (
            format!("createUser({{ user: {name}, pwd: \"{HIDDEN}\", roles: [] }})"),
            vec!["It may read nothing until it has a role."],
        ),
        Change::Password { .. } => (
            format!("changeUserPassword({name}, \"{HIDDEN}\")"),
            vec!["Its open connections go on."],
        ),
        Change::Drop { .. } => (format!("drop{to}({name})"), vec![]),
        Change::Join { role, .. } => (format!("grantRolesTo{to}({name}, {})", one(role)), vec![]),
        Change::Leave { role, .. } => (
            format!("revokeRolesFrom{to}({name}, {})", one(role)),
            vec!["It may still have the same rights through another role."],
        ),
        Change::Wake { .. } | Change::Grant { .. } | Change::Revoke { .. } => return cannot(),
    };
    if change.password().is_some() {
        notes.push("The server gets the password itself, and hides it in its logs.");
        if !encrypted {
            notes.push(
                "This connection is not encrypted: whoever is on the network can read the password.",
            );
        }
    }
    Ok(Planned::new(format!("{database}.{call}"), &notes))
}

/// The command of the statement that `plan` wrote.
pub async fn run(client: &mut Client, change: &Change) -> Result<()> {
    let who = change.who();
    let name = &who.name;
    let is_role = who.kind == AccountKind::Role;
    let one = |role: &Who| vec![doc! { "role": &role.name, "db": place(role) }];
    let password = change.password().map(|password| password.expose());
    let command = match change {
        Change::Create { .. } => {
            doc! { "createUser": name, "pwd": password, "roles": [] }
        }
        Change::Password { .. } => doc! { "updateUser": name, "pwd": password },
        Change::Drop { .. } if is_role => doc! { "dropRole": name },
        Change::Drop { .. } => doc! { "dropUser": name },
        Change::Join { role, .. } if is_role => {
            doc! { "grantRolesToRole": name, "roles": one(role) }
        }
        Change::Join { role, .. } => doc! { "grantRolesToUser": name, "roles": one(role) },
        Change::Leave { role, .. } if is_role => {
            doc! { "revokeRolesFromRole": name, "roles": one(role) }
        }
        Change::Leave { role, .. } => doc! { "revokeRolesFromUser": name, "roles": one(role) },
        Change::Wake { .. } | Change::Grant { .. } | Change::Revoke { .. } => return cannot(),
    };
    let answer = client.run(place(who), command).await?;
    match outcome(&answer).error {
        Some(error) => Err(error),
        None => Ok(()),
    }
}
