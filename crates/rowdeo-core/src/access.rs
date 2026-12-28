//! The accounts of a server: users, roles, who is in which, and what each may do. The user reviews
//! the statement of a change, and what runs is that same statement, on an account that did not
//! change meanwhile. Only a password differs: it is hidden in what the user reads.

use std::{
    collections::hash_map::DefaultHasher,
    hash::{Hash, Hasher},
};

use serde::{Deserialize, Serialize};

use crate::{Cell, Error, NodeKind, Planned, Result, Secret, Session};

/// Stands for a password in what the user reads.
pub const HIDDEN: &str = "••••••";

/// More rights than that are not read, and a note says so.
pub const MOST_RIGHTS: usize = 2000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AccountKind {
    User,
    Role,
    /// Opens the whole server, where a user only belongs to one database.
    Login,
    ServerRole,
    /// Every account is in it.
    Everyone,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Who {
    pub kind: AccountKind,
    pub name: String,
    /// The second half of a name: where it connects from (MySQL), its database (MongoDB). To make a
    /// user of SQL Server, its login.
    pub place: Option<String>,
}

impl Who {
    pub fn new(kind: AccountKind, name: impl Into<String>, place: Option<String>) -> Self {
        Self {
            kind,
            name: name.into(),
            place,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize)]
pub struct Membership {
    pub role: Who,
    /// The role does nothing until the user turns it on, or it is made active at connection.
    pub asleep: bool,
    /// In a few words, when there is more to it.
    pub detail: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize)]
pub struct Account {
    pub who: Who,
    /// What is special about it, in a few words each.
    pub facts: Vec<String>,
    /// Those it is in itself, not those that come with them.
    pub roles: Vec<Membership>,
    /// Why it cannot be changed here.
    pub fixed: Option<&'static str>,
    /// This connection uses it.
    pub me: bool,
}

impl Account {
    pub fn new(who: Who) -> Self {
        Self {
            who,
            facts: vec![],
            roles: vec![],
            fixed: None,
            me: false,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Accounts {
    pub accounts: Vec<Account>,
    /// What the server does not show, and why.
    pub notes: Vec<String>,
}

/// What was given to one account on one thing. Never what comes from its roles.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Serialize)]
pub struct Right {
    pub privileges: Vec<String>,
    /// What it is on, in words.
    pub on: String,
    /// The `Scope` that can take it back, with the path to give. `None` when Rowdeo cannot.
    pub scope: Option<&'static str>,
    pub path: Vec<String>,
    /// The account may give it to others.
    pub grantable: bool,
    /// Forbidden, whatever the roles say.
    pub denied: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Rights {
    pub rights: Vec<Right>,
    pub notes: Vec<String>,
}

impl Rights {
    /// Adds one privilege to those already known on the same thing.
    pub fn add(&mut self, right: Right) {
        let same = |known: &&mut Right| {
            (&known.on, known.scope, &known.path) == (&right.on, right.scope, &right.path)
                && (known.grantable, known.denied) == (right.grantable, right.denied)
        };
        if let Some(known) = self.rights.iter_mut().find(same) {
            known.privileges.extend(right.privileges);
        } else {
            self.rights.push(right);
        }
    }

    /// Cuts what is too long, and says so. The server was asked for one more than the limit.
    pub fn limit<T>(&mut self, rows: &mut Vec<T>) {
        if rows.len() > MOST_RIGHTS {
            rows.truncate(MOST_RIGHTS);
            self.notes
                .push(format!("Only the first {MOST_RIGHTS} rights are here."));
        }
    }
}

/// What a privilege can be given on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Scope {
    pub name: &'static str,
    pub label: &'static str,
    /// The nodes of the tree that it takes. Empty for the whole server.
    pub at: &'static [NodeKind],
    pub to: &'static [AccountKind],
    /// In the words of the server: only these are ever written in a statement.
    pub privileges: &'static [&'static str],
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Password {
    None,
    Optional,
    Required,
}

/// An account that can be made.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Maker {
    pub kind: AccountKind,
    pub password: Password,
    /// What to ask for `Who::place`, and what it is when the user has no idea.
    pub place: Option<(&'static str, &'static str)>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Access {
    pub makers: &'static [Maker],
    /// Empty where rights only come from roles.
    pub scopes: &'static [Scope],
    /// `Change::Wake`: a role can be made active at each connection.
    pub wakes: bool,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase", deny_unknown_fields)]
pub enum Change {
    Create {
        who: Who,
        password: Option<Secret>,
    },
    Drop {
        who: Who,
    },
    Password {
        who: Who,
        password: Secret,
    },
    Join {
        who: Who,
        role: Who,
    },
    Leave {
        who: Who,
        role: Who,
    },
    /// Makes a role active at each connection.
    Wake {
        who: Who,
        role: Who,
    },
    Grant {
        who: Who,
        scope: String,
        path: Vec<String>,
        privileges: Vec<String>,
    },
    Revoke {
        who: Who,
        scope: String,
        path: Vec<String>,
        privileges: Vec<String>,
    },
}

impl Change {
    pub fn who(&self) -> &Who {
        match self {
            Self::Create { who, .. }
            | Self::Drop { who }
            | Self::Password { who, .. }
            | Self::Join { who, .. }
            | Self::Leave { who, .. }
            | Self::Wake { who, .. }
            | Self::Grant { who, .. }
            | Self::Revoke { who, .. } => who,
        }
    }

    pub fn password(&self) -> Option<&Secret> {
        match self {
            Self::Create { password, .. } => password.as_ref(),
            Self::Password { password, .. } => Some(password),
            _ => None,
        }
    }
}

/// What the user saw.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Review {
    #[serde(flatten)]
    pub plan: Planned,
    /// The statement has a password, hidden here.
    pub hides: bool,
    /// How the account was then.
    pub state: String,
}

fn no<T>(why: &str) -> Result<T> {
    Err(Error::Unsupported(why.into()))
}

fn is_name(name: &str) -> bool {
    !name.trim().is_empty() && !name.contains('\0')
}

/// Only what `access` announces: the privileges are written as they are.
fn check(access: &Access, change: &Change) -> Result<()> {
    let who = change.who();
    if !is_name(&who.name) || who.place.as_ref().is_some_and(|place| place.contains('\0')) {
        return no("give it a name");
    }
    let empty = change.password().is_some_and(|p| p.expose().is_empty());
    if empty || change.password().is_some_and(|p| p.expose().contains('\0')) {
        return no("give it a password");
    }
    // PUBLIC is a word, not an account: only rights are given to it.
    let gives = matches!(change, Change::Grant { .. } | Change::Revoke { .. });
    if who.kind == AccountKind::Everyone && !gives {
        return no("everyone is not an account");
    }
    let maker = access.makers.iter().find(|maker| maker.kind == who.kind);
    match change {
        Change::Create { password, .. } => match maker.map(|maker| maker.password) {
            None => no("Rowdeo cannot make this on this database"),
            Some(Password::None) if password.is_some() => no("this has no password"),
            Some(Password::Required) if password.is_none() => no("give it a password"),
            Some(_) => Ok(()),
        },
        Change::Password { .. } if maker.is_none_or(|m| m.password == Password::None) => {
            no("this has no password")
        }
        Change::Grant {
            scope,
            path,
            privileges,
            ..
        }
        | Change::Revoke {
            scope,
            path,
            privileges,
            ..
        } => {
            let Some(scope) = access.scopes.iter().find(|known| known.name == scope) else {
                return no("this right cannot be given here");
            };
            let known = |one: &String| scope.privileges.contains(&&**one);
            // What is taken back is in the words of the server: `prepare` looks for it there.
            let gives = matches!(change, Change::Grant { .. });
            if privileges.is_empty() || gives && !privileges.iter().all(known) {
                return no("choose what it may do");
            }
            let fits = scope.at.is_empty() == path.is_empty() && path.iter().all(|n| is_name(n));
            if !fits || !scope.to.contains(&who.kind) {
                return no("this right cannot be given here");
            }
            Ok(())
        }
        _ => Ok(()),
    }
}

/// The account as it is now, its rights, and a mark that changes with them.
async fn look(session: &dyn Session, who: &Who) -> Result<(Option<Account>, Vec<Right>, String)> {
    let accounts = session.accounts().await?.accounts;
    let account = accounts.into_iter().find(|account| account.who == *who);
    let Some(account) = account else {
        return Ok((None, vec![], String::new()));
    };
    let rights = session.rights(who).await?.rights;
    let mut hasher = DefaultHasher::new();
    (&account, &rights).hash(&mut hasher);
    let state = format!("{:016x}", hasher.finish());
    Ok((Some(account), rights, state))
}

/// Writes nothing.
pub async fn review(session: &dyn Session, access: &Access, change: &Change) -> Result<Review> {
    Ok(prepare(session, access, change).await?.0)
}

async fn prepare(
    session: &dyn Session,
    access: &Access,
    change: &Change,
) -> Result<(Review, Option<Account>)> {
    check(access, change)?;
    let (account, rights, state) = look(session, change.who()).await?;
    match (change, &account) {
        (Change::Create { .. }, Some(_)) => return no("There is already one with this name."),
        (Change::Create { .. }, None) => {}
        (_, None) => return no("It is not there any more: read the accounts again."),
        (_, Some(account)) => {
            if let Some(why) = account.fixed {
                return no(why);
            }
            if account.me && matches!(change, Change::Drop { .. }) {
                return no("This connection uses it: another account has to drop it.");
            }
        }
    }
    if let Change::Revoke {
        scope,
        path,
        privileges,
        ..
    } = change
    {
        let here = |right: &&Right| right.scope == Some(&**scope) && right.path == *path;
        let held = rights
            .iter()
            .filter(here)
            .flat_map(|right| &right.privileges);
        let held: Vec<_> = held.collect();
        if !privileges.iter().all(|one| held.contains(&one)) {
            return no("It does not have this right any more: read the accounts again.");
        }
    }
    let mut plan = session.plan_access(change, account.as_ref()).await?;
    if account.as_ref().is_some_and(|account| account.me) {
        plan.notes.push(match change {
            Change::Password { .. } => {
                "This connection uses it: edit the connection right after, with the new password."
            }
            _ => "This connection uses it: what it may do here changes too.",
        });
    }
    let review = Review {
        plan,
        hides: change.password().is_some(),
        state,
    };
    Ok((review, account))
}

/// Does what was reviewed, or nothing.
// ponytail: as for an action on a table, a change made in the few milliseconds between this check and
// the statement is not seen.
pub async fn run(
    session: &dyn Session,
    access: &Access,
    change: &Change,
    sql: &str,
    state: &str,
) -> Result<()> {
    let (now, account) = prepare(session, access, change).await?;
    if now.state != state || now.plan.sql != sql {
        return no(
            "It changed since you reviewed this. Nothing was done: read the accounts again and look at it.",
        );
    }
    let done = session.change_access(change, account.as_ref()).await;
    done.map_err(|error| match error {
        Error::Server {
            code,
            message,
            line,
        } => Error::Server {
            code,
            message: without(message, change.password()),
            line,
        },
        lost @ Error::Connection(_) => lost.and(
            "The connection was lost meanwhile: read the accounts again to see if it was done.",
        ),
        other => other,
    })?;
    // Some servers only warn that they did nothing.
    let changes = matches!(
        change,
        Change::Join { .. }
            | Change::Leave { .. }
            | Change::Wake { .. }
            | Change::Grant { .. }
            | Change::Revoke { .. }
    );
    if changes && look(session, change.who()).await?.2 == state {
        return no(
            "The server accepted it, but nothing changed. Either it was already so, or your account may not give or take this right.",
        );
    }
    Ok(())
}

/// Some servers quote the statement in their errors, with the password as a literal of SQL or JSON.
// ponytail: a server that cuts the statement in the middle of the password would show its start.
fn without(message: String, password: Option<&Secret>) -> String {
    let Some(password) = password.map(Secret::expose) else {
        return message;
    };
    let mut forms = vec![];
    for text in [password.to_owned(), password.replace('\\', r"\\")] {
        forms.extend([
            text.replace('\'', "''"),
            text.replace('\'', r"\'"),
            text.replace('"', "\\\""),
            text,
        ]);
    }
    // One may be a part of another.
    forms.sort_by_key(|form| std::cmp::Reverse(form.len()));
    forms
        .iter()
        .fold(message, |message, form| message.replace(form, HIDDEN))
}

/// The cells of a row, one after the other. An empty text is none.
pub struct Cells(std::vec::IntoIter<Cell>);

impl Cells {
    pub fn new(row: Vec<Cell>) -> Self {
        Self(row.into_iter())
    }

    pub fn cell(&mut self) -> Option<String> {
        self.0.next().flatten().filter(|text| !text.is_empty())
    }

    pub fn text(&mut self) -> String {
        self.cell().unwrap_or_default()
    }

    /// From `1`, `Y`, `t` or `true`, whatever the server writes.
    pub fn yes(&mut self) -> bool {
        let text = self.text();
        ["1", "Y", "YES", "t", "true"].contains(&&*text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ACCESS: Access = Access {
        makers: &[Maker {
            kind: AccountKind::User,
            password: Password::Required,
            place: None,
        }],
        wakes: false,
        scopes: &[Scope {
            name: "table",
            label: "A table",
            at: &[NodeKind::Table],
            to: &[AccountKind::User],
            privileges: &["SELECT"],
        }],
    };

    #[test]
    fn only_writes_what_is_announced() {
        let allowed = |json: &str| {
            let change: Change = serde_json::from_str(json).unwrap();
            check(&ACCESS, &change).is_ok()
        };
        let user = r#""who":{"kind":"user","name":"a","place":null}"#;
        let grant = |scope: &str, path: &str, privilege: &str| {
            allowed(&format!(
                r#"{{"type":"grant",{user},"scope":"{scope}","path":{path},"privileges":[{privilege}]}}"#
            ))
        };
        assert!(grant("table", r#"["s","t"]"#, r#""SELECT""#));
        assert!(!grant("table", r#"["s","t"]"#, r#""SELECT ON x TO y; --""#));
        assert!(!grant("table", r#"["s","t"]"#, ""));
        assert!(!grant("table", "[]", r#""SELECT""#));
        assert!(!grant("schema", r#"["s"]"#, r#""SELECT""#));
        assert!(allowed(&format!(
            r#"{{"type":"create",{user},"password":"x"}}"#
        )));
        assert!(!allowed(&format!(
            r#"{{"type":"create",{user},"password":""}}"#
        )));
        assert!(!allowed(&format!(
            r#"{{"type":"create",{user},"password":null}}"#
        )));
        let role =
            r#"{"type":"create","who":{"kind":"role","name":"a","place":null},"password":null}"#;
        assert!(!allowed(role));
    }

    #[test]
    fn a_password_is_never_printed() {
        let change: Change = serde_json::from_str(
            r#"{"type":"password","who":{"kind":"user","name":"a","place":null},"password":"hunter2"}"#,
        )
        .unwrap();
        assert!(!format!("{change:?}").contains("hunter2"));
        let message = without("near 'hunter2'".into(), change.password());
        assert_eq!(message, format!("near '{HIDDEN}'"));
        let password = Secret::new(r#"it's\a"b"#);
        for quoted in [
            r#"it's\a"b"#,
            r#"it''s\a"b"#,
            r#"it''s\\a"b"#,
            r#"it\'s\\a"b"#,
            r#"it's\\a\"b"#,
        ] {
            let message = without(format!("near '{quoted}'"), Some(&password));
            assert_eq!(message, format!("near '{HIDDEN}'"), "{quoted}");
        }
    }
}
