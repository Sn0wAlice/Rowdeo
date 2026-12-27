use serde::{Deserialize, Serialize};

use crate::{Cell, Error, Result};

/// Values by column name, as text.
pub type Values = Vec<(String, Cell)>;

/// A change of one row. `row` holds the whole row as it was read: the driver finds the key in it,
/// and refuses to write over what somebody else changed since.
#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase", deny_unknown_fields)]
pub enum Change {
    /// The server fills in the columns left out.
    Insert {
        values: Values,
    },
    Update {
        row: Values,
        values: Values,
    },
    Delete {
        row: Values,
    },
}

/// Which changes a table accepts on this connection. None by default.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Editing {
    pub insert: bool,
    /// What tells a row from all others. Without it, rows can be neither updated nor deleted.
    pub key: Vec<String>,
    /// Columns to leave out of a copied row: the server gives them a value.
    pub automatic: Vec<String>,
    /// After an error, nothing of a list of changes stays.
    pub all_or_nothing: bool,
    /// The only types of columns whose values can be changed. Empty when they all can.
    pub types: Vec<&'static str>,
}

/// What a statement is about to do, to help the user before it runs. It protects nothing.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Effect {
    /// What it does to more than some rows, in the word of its language.
    pub warning: Option<&'static str>,
    /// The rows it affects mean something, even when there are none.
    pub counts: bool,
}

/// What became of a list of changes, applied in order.
#[derive(Debug, Default)]
pub struct Applied {
    /// The first ones, written for good.
    pub count: usize,
    /// Why the others were not.
    pub error: Option<Error>,
}

impl Error {
    /// Says which change failed, when there are several.
    pub fn of_change(self, index: usize, changes: &[Change]) -> Self {
        let total = changes.len();
        let place = |message| format!("Change {} of {total}: {message}", index + 1);
        match self {
            _ if total == 1 => self,
            Self::Server {
                code,
                message,
                line,
            } => Self::Server {
                code,
                line,
                message: place(message),
            },
            Self::Unsupported(message) => Self::Unsupported(place(message)),
            other => other,
        }
    }
}

/// The value of `column`, which the row must have.
pub fn value_of<'a>(row: &'a Values, column: &str) -> Result<&'a Cell> {
    let found = row.iter().find(|(name, _)| name == column);
    found.map(|(_, value)| value).ok_or_else(|| {
        Error::Unsupported(format!(
            "the row has no \"{column}\": refresh and try again"
        ))
    })
}
