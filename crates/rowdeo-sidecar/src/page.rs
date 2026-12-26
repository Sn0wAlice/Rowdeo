//! Rows as a web page of one file, which loads nothing from the network.

use std::hash::{BuildHasher, RandomState};

use rowdeo_core::{Cell, Column, Kind};
use serde_json::{Value, json};

use crate::format::markup;

const PAGE: &str = include_str!("page.html");
pub const END: &str = "</body>\n</html>\n";

pub fn start(columns: &[Column], kinds: &[Kind], title: &str) -> String {
    let columns = columns.iter().zip(kinds).map(|(column, kind)| {
        json!({ "name": column.name, "type": column.type_name, "number": kind.is_number() })
    });
    // Nothing from the database can guess it. The hasher takes its keys from the system.
    let random = || RandomState::new().hash_one(0);
    let nonce = format!("{:016x}{:016x}", random(), random());
    let title = if title.is_empty() { "Rows" } else { title };
    // The columns go last: their names may hold what is replaced here.
    let (before, after) = PAGE.split_once("{columns}").unwrap_or((PAGE, ""));
    before
        .replace("{nonce}", &nonce)
        .replace("{title}", &markup(title))
        + &data(&columns.collect::<Vec<_>>().into())
        + &after.replace("{nonce}", &nonce)
}

/// Several small parts: browsers refuse a text of more than 512 MB.
pub fn rows(rows: &[Vec<Cell>]) -> String {
    match rows {
        [] => String::new(),
        _ => format!(
            "<script type=\"application/json\" class=\"rows\">{}</script>\n",
            data(&json!(rows))
        ),
    }
}

/// JSON that cannot close the element it is in.
fn data(value: &Value) -> String {
    value.to_string().replace('<', "\\u003c")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nothing_from_the_database_becomes_markup() {
        let hostile = "</script><script>alert(1)</script>{nonce}{title}{columns}<!--";
        let columns = [Column {
            name: hostile.into(),
            type_name: hostile.into(),
        }];
        let start = start(&columns, &[Kind::Text], hostile);
        let page = start + &rows(&[vec![Some(hostile.into())], vec![None]]) + END;
        // The columns, the script of the page and the rows.
        assert_eq!(page.matches("<script").count(), 3);
        assert_eq!(page.matches("</script>").count(), 3);
        assert_eq!(page.matches("alert(1)").count(), 2 + 2 + 1);
        assert_eq!(page.matches("<!--").count(), 0);
        let (_, rows) = page.split_once("class=\"rows\">").unwrap();
        let rows = rows.split_once("</script>").unwrap().0;
        let rows: Value = serde_json::from_str(rows).unwrap();
        assert_eq!(rows, json!([[hostile], [null]]));
        for remote in ["http:", "https:", "url(", "import"] {
            assert!(!PAGE.contains(remote), "{remote}");
        }
    }
}
