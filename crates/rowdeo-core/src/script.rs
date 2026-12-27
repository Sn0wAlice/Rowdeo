//! Rows as SQL text, for the user to paste or to keep in a file. Nothing here runs: what Rowdeo
//! writes itself goes through `Session::apply`, with bound values.

use std::collections::HashSet;

use serde::{Deserialize, Serialize};

use crate::{Cell, Column, Driver, Error, Language, Result, Session};

/// Longer statements are refused by some servers.
const ROWS_PER_INSERT: usize = 500;

/// What a type holds, for the formats that tell numbers from texts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// Whole or decimal, exact.
    Number,
    Float,
    Boolean,
    /// Written `2024-02-29`.
    Date,
    /// Written `2024-02-29 12:34:56.123456`, with `+02` at the end when it has a time zone.
    Timestamp,
    Text,
}

impl Kind {
    pub fn is_number(self) -> bool {
        matches!(self, Self::Number | Self::Float)
    }
}

/// What writing the rows of a table as SQL needs to know of it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Target {
    /// Its full name, in SQL.
    pub name: String,
    /// What tells a row from all others, even on a read-only connection. Empty when nothing does.
    pub key: Vec<String>,
    /// Columns the server fills, and lets nobody write.
    pub computed: Vec<String>,
    /// Columns whose text does not say exactly what they hold.
    #[serde(default)]
    pub ambiguous: Vec<String>,
    /// Number that the database itself gives to each row: its name goes without quotes.
    pub rowid: Option<String>,
    /// SQL that goes before VALUES, if the table needs it.
    pub before_values: Option<String>,
}

impl Target {
    /// Stands in for the table of a result, which is not known.
    pub fn unknown(driver: &dyn Driver) -> Self {
        Self {
            name: driver.quote("table_name"),
            ..Self::default()
        }
    }

    fn column(&self, driver: &dyn Driver, name: &str) -> String {
        if self.rowid.as_deref() == Some(name) {
            return name.to_owned();
        }
        driver.quote(name)
    }

    fn is_writable(&self, name: &str) -> bool {
        self.rowid.as_deref() != Some(name) && !self.computed.iter().any(|c| c == name)
    }

    fn literal(&self, driver: &dyn Driver, column: &Column, cell: &Cell) -> Result<String> {
        if cell.is_some() && self.ambiguous.contains(&column.name) {
            return Err(Error::Unsupported(format!(
                "Column \"{}\": its text does not say exactly what it holds. Leave this column out.",
                column.name
            )));
        }
        literal(driver, column, cell)
    }
}

fn literal(driver: &dyn Driver, column: &Column, cell: &Cell) -> Result<String> {
    let written = driver.literal(&column.type_name, cell);
    written.map_err(|error| match error {
        Error::Unsupported(message) => {
            Error::Unsupported(format!("Column \"{}\": {message}", column.name))
        }
        other => other,
    })
}

/// INSERT statements. The columns that nobody can write are left out.
pub fn insert(
    driver: &dyn Driver,
    target: &Target,
    columns: &[Column],
    rows: &[Vec<Cell>],
) -> Result<String> {
    let written: Vec<_> = (0..columns.len())
        .filter(|i| target.is_writable(&columns[*i].name))
        .collect();
    if written.is_empty() {
        return Err(Error::Unsupported(
            "the server fills these columns itself: they cannot be inserted".into(),
        ));
    }
    let mut known = HashSet::new();
    if let Some(i) = written.iter().find(|i| !known.insert(&columns[**i].name)) {
        return Err(Error::Unsupported(format!(
            "two columns are named \"{}\": select only one of them",
            columns[*i].name
        )));
    }
    let names: Vec<_> = written
        .iter()
        .map(|i| driver.quote(&columns[*i].name))
        .collect();
    let before_values = target.before_values.as_deref().unwrap_or_default();
    let mut sql = String::new();
    for rows in rows.chunks(ROWS_PER_INSERT) {
        sql.push_str(&format!(
            "INSERT INTO {} ({}) {before_values}{}VALUES",
            target.name,
            names.join(", "),
            if before_values.is_empty() { "" } else { " " },
        ));
        for (index, row) in rows.iter().enumerate() {
            let values: Result<Vec<_>> = written
                .iter()
                .map(|i| target.literal(driver, &columns[*i], cell(row, *i)?))
                .collect();
            sql.push_str(if index == 0 { "\n    (" } else { ",\n    (" });
            sql.push_str(&values?.join(", "));
            sql.push(')');
        }
        sql.push_str(";\n");
    }
    Ok(sql)
}

/// One UPDATE per row, of the columns that are not in the key. The rows must hold the key.
pub fn update(
    driver: &dyn Driver,
    target: &Target,
    columns: &[Column],
    rows: &[Vec<Cell>],
) -> Result<String> {
    if target.key.is_empty() {
        return Err(Error::Unsupported(
            "without a primary key, a row cannot be told from the others".into(),
        ));
    }
    let key: Option<Vec<_>> = target
        .key
        .iter()
        .map(|name| columns.iter().position(|column| column.name == *name))
        .collect();
    let key = key.ok_or_else(|| Error::Unsupported("the key of the rows is missing".into()))?;
    let set: Vec<_> = (0..columns.len())
        .filter(|i| !key.contains(i) && target.is_writable(&columns[*i].name))
        .collect();
    if set.is_empty() {
        return Err(Error::Unsupported(
            "select at least one column that can be updated, outside the primary key".into(),
        ));
    }
    let mut sql = String::new();
    for row in rows {
        let set: Result<Vec<_>> = set
            .iter()
            .map(|i| {
                let name = target.column(driver, &columns[*i].name);
                let value = target.literal(driver, &columns[*i], cell(row, *i)?)?;
                Ok(format!("{name} = {value}"))
            })
            .collect();
        let this_row: Result<Vec<_>> = key
            .iter()
            .map(|i| {
                let name = target.column(driver, &columns[*i].name);
                Ok(match cell(row, *i)? {
                    None => format!("{name} IS NULL"),
                    value => format!("{name} = {}", target.literal(driver, &columns[*i], value)?),
                })
            })
            .collect();
        sql.push_str(&format!(
            "UPDATE {} SET {} WHERE {};\n",
            target.name,
            set?.join(", "),
            this_row?.join(" AND ")
        ));
    }
    Ok(sql)
}

/// A statement to start from.
#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct Template {
    pub name: &'static str,
    pub sql: String,
}

/// The statements that make the table or the view at `path`, then some on its columns. Those of the
/// other languages are not written.
pub async fn starters(
    driver: &dyn Driver,
    session: &dyn Session,
    path: &[String],
    writable: bool,
) -> Result<Vec<Template>> {
    let mut all = vec![];
    if let Some(sql) = session.definition(path).await? {
        all.push(Template {
            name: "CREATE",
            sql,
        });
    }
    if matches!(driver.syntax().language, Language::Sql) {
        let columns = session.introspect(path).await?.into_iter();
        let columns = columns.map(|node| Column {
            name: node.name,
            type_name: node.detail.unwrap_or_default(),
        });
        let columns: Vec<_> = columns.collect();
        let target = session.target(path).await?;
        let parameters = !session.parameters("SELECT :a").is_empty();
        all.extend(templates(driver, &target, &columns, writable, parameters));
    }
    Ok(all)
}

/// Statements on every column of a table, or only the one that reads it when it is not `writable`.
/// With `parameters`, the values are `:name`, which Rowdeo asks for. Otherwise a comment holds their
/// place: the server refuses the statement until the user fills it in.
pub fn templates(
    driver: &dyn Driver,
    target: &Target,
    columns: &[Column],
    writable: bool,
    parameters: bool,
) -> Vec<Template> {
    let value = |name: &str| {
        if !parameters {
            let known = columns.iter().find(|column| column.name == name);
            let type_name = known.map_or("value", |column| &column.type_name);
            return format!("/* {} */", type_name.replace("*/", "").replace("/*", ""));
        }
        let is_plain = name.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
            && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_');
        if is_plain {
            return format!(":{name}");
        }
        let at = columns.iter().position(|column| column.name == name);
        format!(":value_{}", at.map_or(0, |at| at + 1))
    };
    let lines = |parts: Vec<String>| parts.join(",\n    ");
    let quoted = |columns: &[&Column]| {
        let names = columns.iter().map(|column| driver.quote(&column.name));
        lines(names.collect())
    };
    let equal = |name: &str| format!("{} = {}", target.column(driver, name), value(name));

    let table = &target.name;
    let all: Vec<_> = columns.iter().collect();
    let mut templates = vec![];
    let mut add = |name, sql| templates.push(Template { name, sql });
    if !all.is_empty() {
        let sql = format!("SELECT\n    {}\nFROM {table};\n", quoted(&all));
        add("SELECT", sql);
    }
    if !writable {
        return templates;
    }
    let written = all.iter().filter(|column| target.is_writable(&column.name));
    let written: Vec<_> = written.copied().collect();
    if !written.is_empty() {
        let values = written.iter().map(|column| value(&column.name)).collect();
        let before = target.before_values.as_deref();
        let before = before.map_or(String::new(), |sql| format!("{sql} "));
        let sql = format!(
            "INSERT INTO {table} (\n    {}\n)\n{before}VALUES (\n    {}\n);\n",
            quoted(&written),
            lines(values)
        );
        add("INSERT", sql);
    }
    // Without a key, nothing tells which row the user means.
    if target.key.is_empty() {
        return templates;
    }
    let row = target.key.iter().map(|name| equal(name));
    let row = row.collect::<Vec<_>>().join("\n    AND ");
    let set = written.iter().map(|column| &column.name);
    let set: Vec<_> = set
        .filter(|name| !target.key.contains(name))
        .map(|name| equal(name))
        .collect();
    if !set.is_empty() {
        let sql = format!("UPDATE {table}\nSET\n    {}\nWHERE {row};\n", lines(set));
        add("UPDATE", sql);
    }
    add("DELETE", format!("DELETE FROM {table}\nWHERE {row};\n"));
    templates
}

/// What goes after IN: each value once, without NULL, which IN never finds.
pub fn list(driver: &dyn Driver, columns: &[Column], rows: &[Vec<Cell>]) -> Result<String> {
    let [column] = columns else {
        return Err(Error::Unsupported("select a single column".into()));
    };
    let mut known = HashSet::new();
    let mut values = vec![];
    for row in rows {
        let value = cell(row, 0)?;
        if value.is_some() && known.insert(value) {
            values.push(literal(driver, column, value)?);
        }
    }
    if values.is_empty() {
        return Err(Error::Unsupported(
            "there is only NULL here, which IN never finds: use IS NULL".into(),
        ));
    }
    Ok(format!("({})", values.join(", ")))
}

fn cell(row: &[Cell], index: usize) -> Result<&Cell> {
    row.get(index)
        .ok_or_else(|| Error::Unsupported("a row has fewer values than columns".into()))
}

/// A number that every database and every JSON reader reads the same, such as `-1.50` or `2e10`.
/// Neither `007`, which may be a code, nor `NaN`.
pub fn is_plain_number(text: &str) -> bool {
    let digits = |text: &str| !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit());
    let text = text.strip_prefix('-').unwrap_or(text);
    let (text, exponent) = match text.split_once(['e', 'E']) {
        Some((text, exponent)) => (text, exponent.strip_prefix(['+', '-']).unwrap_or(exponent)),
        None => (text, "0"),
    };
    let (whole, decimals) = text.split_once('.').unwrap_or((text, "0"));
    digits(whole)
        && digits(decimals)
        && digits(exponent)
        && (whole == "0" || !whole.starts_with('0'))
}

/// `is_plain_number`, without decimals nor exponent.
pub fn is_plain_integer(text: &str) -> bool {
    is_plain_number(text) && !text.contains(['.', 'e', 'E'])
}

/// Two ways to write the same number.
pub fn same_number(one: &str, other: &str) -> bool {
    if digits(one) == digits(other) {
        return true;
    }
    // With an exponent on either side, the same number has many forms.
    let has_exponent = one.contains(['e', 'E']) || other.contains(['e', 'E']);
    has_exponent && one.parse::<f64>().ok() == other.parse::<f64>().ok()
}

/// `1.50` and `-0.0` as `1.5` and `0`.
fn digits(number: &str) -> &str {
    let short = if number.contains('.') {
        number.trim_end_matches('0').trim_end_matches('.')
    } else {
        number
    };
    if short == "-0" { "0" } else { short }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::{ConnectConfig, Product, Session, async_trait};

    struct Fake;

    #[async_trait]
    impl Driver for Fake {
        fn products(&self) -> &'static [Product] {
            &[]
        }
        fn split<'a>(&self, text: &'a str) -> Vec<&'a str> {
            vec![text]
        }
        fn kind(&self, _: &str) -> Kind {
            Kind::Text
        }
        fn literal(&self, type_name: &str, value: &Cell) -> Result<String> {
            match value {
                Some(text) if text == "bad" => Err(Error::Unsupported("no".into())),
                Some(text) => Ok(format!("<{type_name} {text}>")),
                None => Ok("NULL".into()),
            }
        }
        async fn connect(&self, _: &'static Product, _: ConnectConfig) -> Result<Arc<dyn Session>> {
            unreachable!()
        }
    }

    fn columns(names: &[&str]) -> Vec<Column> {
        let column = |name: &&str| Column {
            name: name.to_string(),
            type_name: "t".into(),
        };
        names.iter().map(column).collect()
    }

    fn row(values: &[Option<&str>]) -> Vec<Cell> {
        values.iter().map(|v| v.map(str::to_owned)).collect()
    }

    #[test]
    fn writes_inserts_without_what_the_server_fills() {
        let target = Target {
            name: "s.t".into(),
            computed: vec!["sum".into()],
            rowid: Some("rowid".into()),
            ..Target::default()
        };
        let columns = columns(&["rowid", "a\"b", "sum"]);
        let rows = [
            row(&[Some("1"), Some("x"), Some("9")]),
            row(&[Some("2"), None, None]),
        ];
        assert_eq!(
            insert(&Fake, &target, &columns, &rows).unwrap(),
            "INSERT INTO s.t (\"a\"\"b\") VALUES\n    (<t x>),\n    (NULL);\n"
        );
        assert!(insert(&Fake, &target, &columns[..1], &rows).is_err());
        let ambiguous = Target {
            ambiguous: vec!["a\"b".into()],
            ..target.clone()
        };
        assert!(insert(&Fake, &ambiguous, &columns, &rows[..1]).is_err());
        assert!(insert(&Fake, &ambiguous, &columns, &rows[1..]).is_ok());
        let twice = [columns[1].clone(), columns[1].clone()];
        assert!(insert(&Fake, &target, &twice, &rows).is_err());
        let many = vec![row(&[None, None, None]); ROWS_PER_INSERT + 1];
        let sql = insert(&Fake, &target, &columns, &many).unwrap();
        assert_eq!(sql.matches("INSERT").count(), 2);
        let error = insert(&Fake, &target, &columns, &[row(&[None, Some("bad"), None])]);
        assert_eq!(
            error.unwrap_err().to_string(),
            "Column \"a\"b\": no".to_owned()
        );
    }

    #[test]
    fn never_updates_without_the_whole_key() {
        let mut target = Target {
            name: "t".into(),
            key: vec!["rowid".into(), "k".into()],
            rowid: Some("rowid".into()),
            ..Target::default()
        };
        let all = columns(&["v", "k", "rowid"]);
        let rows = [row(&[Some("x"), None, Some("1")])];
        assert_eq!(
            update(&Fake, &target, &all, &rows).unwrap(),
            "UPDATE t SET \"v\" = <t x> WHERE rowid = <t 1> AND \"k\" IS NULL;\n"
        );
        assert!(update(&Fake, &target, &all[..2], &rows).is_err());
        assert!(update(&Fake, &target, &all[1..], &rows).is_err());
        target.key.clear();
        assert!(update(&Fake, &target, &all, &rows).is_err());
    }

    #[test]
    fn writes_statements_to_fill_in() {
        let target = Target {
            name: "t".into(),
            key: vec!["id".into()],
            computed: vec!["sum".into()],
            ..Target::default()
        };
        let all = columns(&["id", "a b", "sum"]);
        let sql = |writable, parameters| {
            let all = templates(&Fake, &target, &all, writable, parameters);
            let all = all.into_iter().map(|template| template.sql);
            all.map(|sql| sql.split_whitespace().collect::<Vec<_>>().join(" "))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            sql(true, true),
            [
                "SELECT \"id\", \"a b\", \"sum\" FROM t;",
                "INSERT INTO t ( \"id\", \"a b\" ) VALUES ( :id, :value_2 );",
                "UPDATE t SET \"a b\" = :value_2 WHERE \"id\" = :id;",
                "DELETE FROM t WHERE \"id\" = :id;",
            ]
        );
        assert_eq!(sql(true, false)[3], "DELETE FROM t WHERE \"id\" = /* t */;");
        assert_eq!(sql(false, true).len(), 1);
        let keyless = Target {
            key: vec![],
            ..target.clone()
        };
        assert_eq!(templates(&Fake, &keyless, &all, true, true).len(), 2);
    }

    #[test]
    fn lists_each_value_once() {
        let rows = [Some("a"), None, Some("b"), Some("a")].map(|value| row(&[value]));
        assert_eq!(
            list(&Fake, &columns(&["c"]), &rows).unwrap(),
            "(<t a>, <t b>)"
        );
        assert!(list(&Fake, &columns(&["c"]), &rows[1..2]).is_err());
        assert!(list(&Fake, &columns(&["c", "d"]), &rows).is_err());
    }

    #[test]
    fn knows_plain_numbers() {
        for text in ["0", "-1", "1.50", "0.5", "2e10", "1.5E-7", "1e+5"] {
            assert!(is_plain_number(text), "{text}");
        }
        for text in [
            "", "-", "007", "+1", ".5", "5.", "1e", "NaN", "0x1", "1 ", "1;", "--1", "1.2.3",
        ] {
            assert!(!is_plain_number(text), "{text}");
        }
        assert!(is_plain_integer("-12") && !is_plain_integer("1.0") && !is_plain_integer("1e3"));
    }
}
