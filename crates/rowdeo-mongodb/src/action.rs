//! Renames, empties and drops a collection or a view.

use bson::doc;
use rowdeo_core::{Action, Actions, NodeKind, Planned, Result};

use crate::{client::Client, value::quoted, write::outcome};

/// The server renames no view.
pub const ACTIONS: Actions = Actions {
    rename: &[NodeKind::Table],
    empty: &[NodeKind::Table],
    drop: &[NodeKind::Table, NodeKind::View],
};

pub fn plan(collection: &str, kind: NodeKind, action: &Action) -> Planned {
    let place = format!("db.getCollection({})", quoted(collection));
    match action {
        Action::Rename { name } => Planned::new(
            format!("{place}.renameCollection({})", quoted(name)),
            &[
                "Its indexes follow. Views that use the old name become empty, and MongoDB does not check.",
            ],
        ),
        Action::Empty => Planned::new(
            format!("{place}.deleteMany({{}})"),
            &[
                "Its indexes and options stay.",
                "Documents go one by one: after an error, those already deleted stay deleted.",
            ],
        ),
        Action::Drop if kind == NodeKind::Table => Planned::new(
            format!("{place}.drop()"),
            &[
                "Its indexes go with it.",
                "Views that use it become empty, and MongoDB does not check.",
            ],
        ),
        Action::Drop => Planned::new(
            format!("{place}.drop()"),
            &["Other views that use it become empty, and MongoDB does not check."],
        ),
    }
}

/// The command of the statement that `plan` wrote.
pub async fn run(
    client: &mut Client,
    (database, collection): (&str, &str),
    action: &Action,
) -> Result<()> {
    let (place, command) = match action {
        Action::Rename { name } => (
            "admin",
            doc! {
                "renameCollection": format!("{database}.{collection}"),
                "to": format!("{database}.{name}"),
            },
        ),
        Action::Empty => (
            database,
            doc! { "delete": collection, "deletes": [{ "q": {}, "limit": 0 }] },
        ),
        Action::Drop => (database, doc! { "drop": collection }),
    };
    let answer = client.run(place, command).await?;
    match outcome(&answer).error {
        Some(error) => Err(error),
        None => Ok(()),
    }
}
