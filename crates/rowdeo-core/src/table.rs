use serde::Deserialize;

use crate::{Error, Result};

/// Some rows of a table or view, for the table tab.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TableQuery {
    /// Names from the root, as in the tree view.
    pub path: Vec<String>,
    /// What the user typed after WHERE: their own SQL, run with their own rights.
    pub filter: String,
    pub sort: Option<Sort>,
    /// `ALL_ROWS` for no limit.
    pub limit: u32,
    pub offset: u64,
}

/// Reads the whole table in one go, for an export: only the columns of the table, in the order the
/// server likes unless `sort` asks for one.
pub const ALL_ROWS: u32 = 0;

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Sort {
    pub column: String,
    pub descending: bool,
}

impl TableQuery {
    /// `table` and `key` are SQL. The key, when there is one, keeps the order the same from one
    /// page to the next.
    // ponytail: without a key, pages may overlap if the server changes its order meanwhile (likely
    // on a ClickHouse table without ORDER BY). Read them in one go if that turns out to matter.
    pub fn select(&self, table: &str, key: &str, quote: impl Fn(&str) -> String) -> String {
        let mut sql = format!("SELECT * FROM {table}");
        if !self.filter.trim().is_empty() {
            // The line break ends a comment.
            sql.push_str(&format!(" WHERE ({}\n)", self.filter));
        }
        let sort = self.sort.as_ref().map(|sort| {
            let direction = if sort.descending { "DESC" } else { "ASC" };
            format!("{} {direction}", quote(&sort.column))
        });
        let is_page = self.limit != ALL_ROWS;
        let key = (is_page && !key.is_empty()).then(|| key.to_owned());
        let order: Vec<_> = sort.into_iter().chain(key).collect();
        if !order.is_empty() {
            sql.push_str(&format!(" ORDER BY {}", order.join(", ")));
        }
        if is_page {
            sql.push_str(&format!(" LIMIT {} OFFSET {}", self.limit, self.offset));
        }
        sql
    }
}

/// `statement` comes from `TableQuery::select` with `ALL_ROWS` and no sort.
pub fn counting(statement: &str) -> Result<String> {
    let rest = statement.strip_prefix("SELECT *");
    let rest = rest.ok_or_else(|| Error::Unsupported("these rows cannot be counted".into()))?;
    Ok(format!("SELECT COUNT(*){rest}"))
}

/// `1.2M rows, 26 MB`, with what is known.
pub fn size_text(rows: Option<u64>, bytes: Option<u64>) -> Option<String> {
    let rows = rows.map(|rows| {
        let count = short(rows, 1000, &["", "K", "M", "B", "T"]);
        format!("{count} row{}", if rows == 1 { "" } else { "s" })
    });
    let bytes = bytes.map(|bytes| short(bytes, 1024, &[" B", " KB", " MB", " GB", " TB"]));
    let known: Vec<_> = rows.into_iter().chain(bytes).collect();
    (!known.is_empty()).then(|| known.join(", "))
}

fn short(value: u64, step: u64, units: &[&str]) -> String {
    let (mut scaled, mut unit) = (value as f64, 0);
    while scaled >= step as f64 && unit + 1 < units.len() {
        scaled /= step as f64;
        unit += 1;
    }
    // One decimal below ten: 1.2M, but 22K.
    let decimals = usize::from(unit > 0 && scaled < 9.95);
    let number = format!("{scaled:.decimals$}");
    let number = number.strip_suffix(".0").unwrap_or(&number);
    format!("{number}{}", units[unit])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_are_short() {
        for (rows, bytes, expected) in [
            (Some(0), Some(0), Some("0 rows, 0 B")),
            (Some(1), None, Some("1 row")),
            (Some(999), Some(1024), Some("999 rows, 1 KB")),
            (
                Some(1_234_567),
                Some(26 * 1024 * 1024),
                Some("1.2M rows, 26 MB"),
            ),
            (Some(22_400), Some(u64::MAX), Some("22K rows, 16777216 TB")),
            (None, None, None),
        ] {
            assert_eq!(size_text(rows, bytes).as_deref(), expected);
        }
    }

    #[test]
    fn selects_only_what_is_asked() {
        let mut query = TableQuery {
            path: vec![],
            filter: " ".into(),
            sort: None,
            limit: 10,
            offset: 0,
        };
        let quote = |name: &str| format!("<{name}>");
        assert_eq!(
            query.select("t", "", quote),
            "SELECT * FROM t LIMIT 10 OFFSET 0"
        );
        query.filter = "a = 1 -- note".into();
        query.sort = Some(Sort {
            column: "a".into(),
            descending: true,
        });
        assert_eq!(
            query.select("t", "id", quote),
            "SELECT * FROM t WHERE (a = 1 -- note\n) ORDER BY <a> DESC, id LIMIT 10 OFFSET 0"
        );
        query.limit = ALL_ROWS;
        assert_eq!(
            query.select("t", "id", quote),
            "SELECT * FROM t WHERE (a = 1 -- note\n) ORDER BY <a> DESC"
        );
        query.sort = None;
        assert_eq!(
            counting(&query.select("t", "id", quote)).unwrap(),
            "SELECT COUNT(*) FROM t WHERE (a = 1 -- note\n)"
        );
    }
}
