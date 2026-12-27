//! What can be done to a whole table or view. The user reviews the statement, and what runs is that
//! same statement, on an object that did not change meanwhile.

use serde::{Deserialize, Serialize};

use crate::{Error, NodeKind, Result, Session};

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase", deny_unknown_fields)]
pub enum Action {
    /// It stays where it is.
    Rename {
        name: String,
    },
    /// Takes every row out.
    Empty,
    Drop,
}

/// The kinds of objects that accept each action. None by default.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct Actions {
    pub rename: &'static [NodeKind],
    pub empty: &'static [NodeKind],
    pub drop: &'static [NodeKind],
}

impl Actions {
    pub const NONE: Self = Self {
        rename: &[],
        empty: &[],
        drop: &[],
    };

    pub fn allow(&self, kind: NodeKind, action: &Action) -> bool {
        let kinds = match action {
            Action::Rename { .. } => self.rename,
            Action::Empty => self.empty,
            Action::Drop => self.drop,
        };
        kinds.contains(&kind)
    }
}

/// How the driver does it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Planned {
    /// A single statement, as it runs.
    pub sql: String,
    /// What else changes, or stops working, and the user may not expect.
    pub notes: Vec<&'static str>,
}

impl Planned {
    pub fn new(sql: String, notes: &[&'static str]) -> Self {
        Self {
            sql,
            notes: notes.to_vec(),
        }
    }
}

/// What the user saw.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Review {
    #[serde(flatten)]
    pub plan: Planned,
    /// How the object was then.
    pub state: String,
}

/// Writes nothing.
pub async fn review(
    session: &dyn Session,
    path: &[String],
    kind: NodeKind,
    action: &Action,
) -> Result<Review> {
    if let Action::Rename { name } = action {
        if name.trim().is_empty() || name.contains('\0') {
            return Err(Error::Unsupported("give it a name".into()));
        }
        if path.last() == Some(name) {
            return Err(Error::Unsupported("this is already its name".into()));
        }
    }
    let state = session.state(path).await?;
    let state = state
        .ok_or_else(|| Error::Unsupported("It is not there any more: refresh the tree.".into()))?;
    let plan = session.plan_action(path, kind, action).await?;
    Ok(Review { plan, state })
}

/// Does what was reviewed, or nothing.
// ponytail: a change made between this check and the statement, a few milliseconds, is not seen.
// Closing that needs a lock held over both, which most of these servers do not have.
pub async fn run(
    session: &dyn Session,
    path: &[String],
    kind: NodeKind,
    action: &Action,
    sql: &str,
    state: &str,
) -> Result<()> {
    let now = review(session, path, kind, action).await?;
    if now.state != state || now.plan.sql != sql {
        return Err(Error::Unsupported(
            "It changed since you reviewed this. Nothing was done: refresh the tree and look at it again.".into(),
        ));
    }
    let done = session.act(path, action, sql).await;
    done.map_err(|error| match error {
        lost @ Error::Connection(_) => {
            lost.and("The connection was lost meanwhile: refresh the tree to see if it was done.")
        }
        other => other,
    })
}
