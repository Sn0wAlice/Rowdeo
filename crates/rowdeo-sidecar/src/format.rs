//! Rows as text, for the clipboard and for files.

use std::{collections::HashSet, sync::Arc};

use rowdeo_core::{
    Cell, Column, Driver, Kind, Result, Target,
    script::{self, is_plain_number},
};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::page;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Format {
    Csv,
    /// CSV that no spreadsheet runs a formula from: these values start with an apostrophe.
    SafeCsv,
    Json,
    Markdown,
    Html,
    /// A web page that searches and sorts its rows by itself.
    Page,
    Xml,
    Insert,
    Update,
    List,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct Formatted {
    pub text: String,
    /// Values left as they are, that a spreadsheet would run as formulas.
    pub formulas: usize,
    /// NULL values left out, since IN never finds them.
    pub nulls: usize,
}

pub fn format(
    driver: Arc<dyn Driver>,
    format: Format,
    target: Option<Target>,
    columns: Vec<Column>,
    rows: &[Vec<Cell>],
) -> Result<Formatted> {
    let mut writer = Writer::new(driver, format, target, columns, "");
    let text = writer.start() + &writer.rows(rows)? + writer.end();
    Ok(Formatted {
        text,
        formulas: writer.formulas,
        nulls: match format {
            Format::List => rows.iter().flatten().filter(|cell| cell.is_none()).count(),
            _ => 0,
        },
    })
}

/// Writes rows as they come: `start`, `rows` as many times as needed, then `end`.
pub struct Writer {
    driver: Arc<dyn Driver>,
    format: Format,
    target: Target,
    columns: Vec<Column>,
    kinds: Vec<Kind>,
    title: String,
    is_empty: bool,
    /// Values left as they are, that a spreadsheet would run as formulas.
    pub formulas: usize,
}

impl Writer {
    /// `target` is `None` when the rows are not those of a table.
    pub fn new(
        driver: Arc<dyn Driver>,
        format: Format,
        target: Option<Target>,
        columns: Vec<Column>,
        title: &str,
    ) -> Self {
        Self {
            target: target.unwrap_or_else(|| Target::unknown(driver.as_ref())),
            kinds: kinds(driver.as_ref(), &columns),
            driver,
            format,
            columns,
            title: title.to_owned(),
            is_empty: true,
            formulas: 0,
        }
    }

    pub fn start(&mut self) -> String {
        let columns = &self.columns;
        match self.format {
            Format::Csv | Format::SafeCsv => {
                let names = columns.iter().map(|column| &*column.name);
                self.formulas += self.count_formulas(names.clone());
                csv_line(names.map(Some), self.format == Format::SafeCsv)
            }
            Format::Json => "[".into(),
            Format::Markdown => markdown_start(columns, &self.kinds),
            Format::Html => html_start(columns),
            Format::Page => page::start(columns, &self.kinds, &self.title),
            Format::Xml => "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<rows>\n".into(),
            Format::Insert | Format::Update | Format::List => String::new(),
        }
    }

    pub fn rows(&mut self, rows: &[Vec<Cell>]) -> Result<String> {
        let (driver, columns) = (self.driver.as_ref(), &self.columns);
        let text = match self.format {
            Format::Csv | Format::SafeCsv => {
                let cells = rows.iter().flatten().filter_map(Option::as_deref);
                self.formulas += self.count_formulas(cells);
                let safe = self.format == Format::SafeCsv;
                let line = |row: &Vec<Cell>| csv_line(row.iter().map(Option::as_deref), safe);
                rows.iter().map(line).collect()
            }
            Format::Json => {
                let names = unique_names(columns);
                let objects = rows.iter().map(|row| json_object(&names, &self.kinds, row));
                let first = if self.is_empty { "\n" } else { ",\n" };
                match rows {
                    [] => String::new(),
                    _ => first.to_owned() + &join(objects, ",\n"),
                }
            }
            Format::Markdown => rows.iter().map(|row| markdown_row(row)).collect(),
            Format::Html => rows.iter().map(|row| html_row(row)).collect(),
            Format::Page => page::rows(rows),
            Format::Xml => xml_rows(columns, rows),
            Format::Insert => script::insert(driver, &self.target, columns, rows)?,
            Format::Update => script::update(driver, &self.target, columns, rows)?,
            Format::List => script::list(driver, columns, rows)?,
        };
        self.is_empty &= rows.is_empty();
        Ok(text)
    }

    pub fn end(&self) -> &'static str {
        match self.format {
            Format::Json => "\n]\n",
            Format::Html => "</tbody>\n</table>\n",
            Format::Page => page::END,
            Format::Xml => "</rows>\n",
            _ => "",
        }
    }

    fn count_formulas<'a>(&self, texts: impl Iterator<Item = &'a str>) -> usize {
        match self.format {
            Format::Csv => texts.filter(|text| is_formula(text)).count(),
            _ => 0,
        }
    }
}

pub fn kinds(driver: &dyn Driver, columns: &[Column]) -> Vec<Kind> {
    let kind = |column: &Column| driver.kind(&column.type_name);
    columns.iter().map(kind).collect()
}

fn is_formula(text: &str) -> bool {
    text.starts_with(['=', '+', '-', '@', '\t', '\r'])
        && !is_plain_number(text.strip_prefix('+').unwrap_or(text))
}

/// NULL is an empty field, and an empty text is `""`, as PostgreSQL writes and reads them.
fn csv_line<'a>(cells: impl Iterator<Item = Option<&'a str>>, safe: bool) -> String {
    let field = |text: &str| {
        let text = match safe && is_formula(text) {
            true => format!("'{text}"),
            false => text.to_owned(),
        };
        if text.is_empty() || text.contains(['"', ',', '\n', '\r']) {
            return format!("\"{}\"", text.replace('"', "\"\""));
        }
        text
    };
    join(cells.map(|cell| cell.map(field).unwrap_or_default()), ",") + "\n"
}

fn join(parts: impl Iterator<Item = String>, separator: &str) -> String {
    parts.collect::<Vec<_>>().join(separator)
}

/// Most readers keep only one of two columns with the same name: the second becomes `name_2`.
pub fn unique_names(columns: &[Column]) -> Vec<String> {
    let mut used: HashSet<_> = columns.iter().map(|column| column.name.clone()).collect();
    let mut seen = HashSet::new();
    let names = columns.iter().map(|column| {
        if seen.insert(&column.name) {
            return column.name.clone();
        }
        let mut names = (2..).map(|number| format!("{}_{number}", column.name));
        let name = names.find(|name| !used.contains(name)).unwrap_or_default();
        used.insert(name.clone());
        name
    });
    names.collect()
}

fn json_object(names: &[String], kinds: &[Kind], row: &[Cell]) -> String {
    let fields = names.iter().zip(kinds).zip(row);
    let fields = fields.map(|((name, kind), cell)| {
        let value = match (kind, cell.as_deref()) {
            (_, None) => "null".into(),
            (Kind::Boolean, Some("t" | "true")) => "true".into(),
            (Kind::Boolean, Some("f" | "false")) => "false".into(),
            (kind, Some(text)) if kind.is_number() && is_short_number(text) => text.to_owned(),
            (_, Some(text)) => quoted(text),
        };
        format!("    {}: {value}", quoted(name))
    });
    format!("  {{\n{}\n  }}", join(fields, ",\n"))
}

fn quoted(text: &str) -> String {
    Value::from(text).to_string()
}

/// Readers of JSON and Excel keep numbers as 64-bit floats: all digits survive up to 15 of them.
pub fn is_short_number(text: &str) -> bool {
    let mantissa = text.split(['e', 'E']).next().unwrap_or_default();
    let digits: String = mantissa.chars().filter(char::is_ascii_digit).collect();
    let digits = digits.trim_start_matches('0');
    is_plain_number(text)
        && digits.len() <= 15
        && (digits.is_empty() || text.parse::<f64>().is_ok_and(f64::is_normal))
}

fn markdown_line(cells: impl Iterator<Item = String>) -> String {
    format!("| {} |\n", join(cells, " | "))
}

fn markdown_start(columns: &[Column], kinds: &[Kind]) -> String {
    let names = columns.iter().map(|column| markdown_text(&column.name));
    let rules = kinds.iter().map(|kind| match kind.is_number() {
        true => "---:".to_owned(),
        false => "---".to_owned(),
    });
    markdown_line(names) + &markdown_line(rules)
}

fn markdown_row(row: &[Cell]) -> String {
    markdown_line(row.iter().map(|cell| match cell {
        Some(text) => markdown_text(text),
        None => "*NULL*".into(),
    }))
}

fn markdown_text(text: &str) -> String {
    let text = text.replace("\r\n", "\n");
    let mut escaped = String::new();
    let mut before = ' ';
    let mut chars = text.chars().peekable();
    while let Some(char) = chars.next() {
        match char {
            '\n' | '\r' => escaped.push_str("<br>"),
            // Means nothing inside a word, such as `user_id`.
            '_' if before.is_alphanumeric()
                && chars.peek().is_some_and(|c| c.is_alphanumeric()) =>
            {
                escaped.push('_');
            }
            '\\' | '`' | '*' | '_' | '[' | ']' | '<' | '>' | '|' | '~' | '&' => {
                escaped.extend(['\\', char]);
            }
            char => escaped.push(char),
        }
        before = char;
    }
    escaped
}

pub fn markup(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

fn html_text(text: &str) -> String {
    markup(text)
        .replace("\r\n", "\n")
        .replace(['\n', '\r'], "<br>")
}

fn html_start(columns: &[Column]) -> String {
    let names = columns
        .iter()
        .map(|column| format!("<th>{}</th>", html_text(&column.name)));
    let names = join(names, "");
    format!("<table>\n<thead>\n<tr>{names}</tr>\n</thead>\n<tbody>\n")
}

fn html_row(row: &[Cell]) -> String {
    let cells = row.iter().map(|cell| match cell {
        Some(text) => format!("<td>{}</td>", html_text(text)),
        None => "<td><em>NULL</em></td>".into(),
    });
    format!("<tr>{}</tr>\n", join(cells, ""))
}

/// Names go in attributes: most are not valid names of elements.
fn xml_rows(columns: &[Column], rows: &[Vec<Cell>]) -> String {
    let names: Vec<_> = columns
        .iter()
        .map(|column| xml_text(&column.name))
        .collect();
    let mut text = String::new();
    for row in rows {
        text += "  <row>\n";
        for (name, cell) in names.iter().zip(row) {
            text += &match cell {
                Some(value) => {
                    format!("    <column name=\"{name}\">{}</column>\n", xml_text(value))
                }
                None => format!("    <column name=\"{name}\" null=\"true\"/>\n"),
            };
        }
        text += "  </row>\n";
    }
    text
}

fn xml_text(text: &str) -> String {
    markup(text)
        .chars()
        .map(|char| match char {
            // Readers turn them into something else unless they are written this way.
            '\n' | '\r' | '\t' => format!("&#{};", char as u32),
            // XML has no way to hold them.
            '\0'..='\x1f' | '\u{fffe}' | '\u{ffff}' => '\u{fffd}'.to_string(),
            char => char.to_string(),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::drivers;

    fn postgres() -> Arc<dyn Driver> {
        let mut drivers = drivers::all().into_iter();
        let is_postgres = |driver: &Arc<dyn Driver>| driver.products()[0].id == "postgres";
        drivers.find(is_postgres).unwrap()
    }

    /// Written in two parts, as a file is. PostgreSQL gives the kinds.
    fn write(format: Format, columns: &[(&str, &str)], rows: &[Vec<Cell>]) -> (String, usize) {
        let columns = columns.iter().map(|(name, type_name)| Column {
            name: name.to_string(),
            type_name: type_name.to_string(),
        });
        let mut writer = Writer::new(postgres(), format, None, columns.collect(), "");
        let (first, others) = rows.split_at(1);
        let text = writer.start()
            + &writer.rows(first).unwrap()
            + &writer.rows(&[]).unwrap()
            + &writer.rows(others).unwrap()
            + writer.end();
        (text, writer.formulas)
    }

    fn row(values: &[Option<&str>]) -> Vec<Cell> {
        values.iter().map(|v| v.map(str::to_owned)).collect()
    }

    #[test]
    fn csv_tells_null_from_empty_and_can_disarm_formulas() {
        let columns = [("a", "text"), ("b,\"c\"", "text")];
        let rows = [row(&[None, Some("")]), row(&[Some("=1+1"), Some("x\ny")])];
        let text = "a,\"b,\"\"c\"\"\"\n,\"\"\n=1+1,\"x\ny\"\n";
        assert_eq!(write(Format::Csv, &columns, &rows), (text.into(), 1));
        let (safe, formulas) = write(Format::SafeCsv, &columns, &rows);
        assert!(safe.contains("\n'=1+1,") && formulas == 0);
        for text in ["=1", "+a", "-1+1", "@x", "\t=1", "-"] {
            assert!(is_formula(text), "{text}");
        }
        for text in ["-1.5", "+5", "a=1", "", "-2e10"] {
            assert!(!is_formula(text), "{text}");
        }
    }

    #[test]
    fn json_keeps_every_digit_and_every_column() {
        let columns = [
            ("n", "numeric"),
            ("n", "float8"),
            ("n_2", "text"),
            ("b", "bool"),
        ];
        let rows = [
            row(&[Some("1.50"), Some("9007199254740993"), Some("1"), Some("t")]),
            row(&[Some("NaN"), Some("1e999"), None, Some("false")]),
        ];
        let text = write(Format::Json, &columns, &rows).0;
        assert!(
            text.contains("\"n\": 1.50,\n    \"n_3\": \"9007199254740993\""),
            "{text}"
        );
        let expected = serde_json::json!([
            { "n": 1.5, "n_3": "9007199254740993", "n_2": "1", "b": true },
            { "n": "NaN", "n_3": "1e999", "n_2": null, "b": false },
        ]);
        assert_eq!(serde_json::from_str::<Value>(&text).unwrap(), expected);
    }

    #[test]
    fn markup_stays_text() {
        let columns = [("user_id", "int4"), ("<b>", "text")];
        let rows = [
            row(&[Some("a|b\r\n_c_ \\"), None]),
            row(&[Some("<i>&\""), Some("\u{1}\n")]),
        ];
        assert_eq!(
            write(Format::Markdown, &columns, &rows[..1]).0,
            "| user_id | \\<b\\> |\n| ---: | --- |\n| a\\|b<br>\\_c\\_ \\\\ | *NULL* |\n"
        );
        let html = write(Format::Html, &columns, &rows).0;
        assert!(html.contains("<th>&lt;b&gt;</th>"), "{html}");
        assert!(
            html.contains("<td>a|b<br>_c_ \\</td><td><em>NULL</em></td>"),
            "{html}"
        );
        let xml = write(Format::Xml, &columns, &rows).0;
        assert!(
            xml.contains("<column name=\"&lt;b&gt;\" null=\"true\"/>"),
            "{xml}"
        );
        assert!(xml.contains(">&lt;i&gt;&amp;&quot;</column>"), "{xml}");
        assert!(xml.contains(">\u{fffd}&#10;</column>"), "{xml}");
    }
}
