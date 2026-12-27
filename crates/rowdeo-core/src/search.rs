//! Looking for a text in every column of a table. The drivers say how to read each column as the
//! grid shows it, and which ones are worth reading is decided here.

use serde::Serialize;

/// What the text of a column can be made of.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Holds {
    Text,
    Number,
    /// Dates, with or without a time.
    Time,
    /// Its text says nothing worth finding: binary data, booleans.
    Nothing,
}

impl Holds {
    /// Reading the others would only cost time.
    fn accepts(self, text: &str) -> bool {
        let signs = match self {
            Self::Text => return true,
            Self::Nothing => return false,
            Self::Number => "+-.e",
            // PostgreSQL and DuckDB write `(BC)`.
            Self::Time => "+-.: tz(bc)",
        };
        let text = text.to_ascii_lowercase();
        matches!(text.trim_start_matches('-'), "nan" | "inf" | "infinity")
            || text
                .chars()
                .all(|c| c.is_ascii_digit() || signs.contains(c))
    }
}

/// How to find a text in a table.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Search {
    /// Names of all the columns.
    pub columns: Vec<String>,
    /// SQL for `TableQuery::filter`: the rows with the text in one of their columns, in any case.
    /// `None` when no column can hold it.
    pub filter: Option<String>,
    /// Those of `columns` that are never read, whatever the text.
    pub unread: Vec<String>,
    /// The names of the columns that `filter` reads, each with its own condition.
    #[serde(skip)]
    pub conditions: Vec<(String, String)>,
}

impl Search {
    /// Each column has its name, what it holds, and the condition that finds the text in it.
    pub fn new(text: &str, columns: impl IntoIterator<Item = (String, Holds, String)>) -> Self {
        let mut search = Self {
            columns: vec![],
            filter: None,
            unread: vec![],
            conditions: vec![],
        };
        for (name, holds, condition) in columns {
            search.columns.push(name.clone());
            if holds == Holds::Nothing {
                search.unread.push(name);
            } else if holds.accepts(text) {
                search.conditions.push((name, condition));
            }
        }
        if !search.conditions.is_empty() {
            let conditions: Vec<_> = search.conditions.iter().map(|c| &*c.1).collect();
            search.filter = Some(conditions.join(" OR "));
        }
        search
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_only_the_columns_that_can_hold_the_text() {
        let search = |text: &str| {
            let columns = [
                ("t", Holds::Text),
                ("n", Holds::Number),
                ("d", Holds::Time),
                ("b", Holds::Nothing),
            ];
            Search::new(text, columns.map(|(n, h)| (n.into(), h, n.to_uppercase())))
        };
        for (text, filter) in [
            ("Ada", "T"),
            ("12", "T OR N OR D"),
            ("-1.5e3", "T OR N"),
            ("2024-02-29 12:34", "T OR D"),
            ("1 000", "T OR D"),
            ("-Infinity", "T OR N OR D"),
            ("٣", "T"),
        ] {
            assert_eq!(search(text).filter.as_deref(), Some(filter), "{text}");
        }
        assert_eq!(search("Ada").columns, ["t", "n", "d", "b"]);
        assert_eq!(search("Ada").unread, ["b"]);
        let number = [("n".into(), Holds::Number, "N".into())];
        assert_eq!(Search::new("Ada", number).filter, None);
    }
}
