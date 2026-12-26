//! Rows as text, for the clipboard.

use std::collections::HashSet;

use rowdeo_core::{
    Cell, Column, Driver, Kind, Result, Target,
    script::{self, is_plain_number},
};
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Format {
    Csv,
    /// CSV that no spreadsheet runs a formula from: these values start with an apostrophe.
    SafeCsv,
    Json,
    Markdown,
    Html,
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
    driver: &dyn Driver,
    format: Format,
    target: Option<Target>,
    columns: &[Column],
    rows: &[Vec<Cell>],
) -> Result<Formatted> {
    let target = target.unwrap_or_else(|| Target::unknown(driver));
    let kinds: Vec<_> = columns
        .iter()
        .map(|column| driver.kind(&column.type_name))
        .collect();
    let cells = || rows.iter().flatten();
    let text = match format {
        Format::Csv | Format::SafeCsv => csv(columns, rows, format == Format::SafeCsv),
        Format::Json => json(columns, &kinds, rows),
        Format::Markdown => markdown(columns, &kinds, rows),
        Format::Html => html(columns, rows),
        Format::Xml => xml(columns, rows),
        Format::Insert => script::insert(driver, &target, columns, rows)?,
        Format::Update => script::update(driver, &target, columns, rows)?,
        Format::List => script::list(driver, columns, rows)?,
    };
    Ok(Formatted {
        text,
        formulas: match format {
            Format::Csv => {
                let names = columns.iter().map(|column| &column.name);
                let values = names.chain(cells().flatten());
                values.filter(|text| is_formula(text)).count()
            }
            _ => 0,
        },
        nulls: match format {
            Format::List => cells().filter(|cell| cell.is_none()).count(),
            _ => 0,
        },
    })
}

fn is_formula(text: &str) -> bool {
    text.starts_with(['=', '+', '-', '@', '\t', '\r'])
        && !is_plain_number(text.strip_prefix('+').unwrap_or(text))
}

/// NULL is an empty field, and an empty text is `""`, as PostgreSQL writes and reads them.
fn csv(columns: &[Column], rows: &[Vec<Cell>], safe: bool) -> String {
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
    let mut lines = vec![join(columns.iter().map(|column| field(&column.name)), ",")];
    lines.extend(rows.iter().map(|row| {
        let fields = row.iter().map(|cell| cell.as_deref().map(field));
        join(fields.map(Option::unwrap_or_default), ",")
    }));
    lines.join("\n") + "\n"
}

fn join(parts: impl Iterator<Item = String>, separator: &str) -> String {
    parts.collect::<Vec<_>>().join(separator)
}

fn json(columns: &[Column], kinds: &[Kind], rows: &[Vec<Cell>]) -> String {
    // Most readers keep only one of two keys with the same name.
    let mut used: HashSet<_> = columns.iter().map(|column| column.name.clone()).collect();
    let mut seen = HashSet::new();
    let names: Vec<_> = columns
        .iter()
        .map(|column| {
            if seen.insert(&column.name) {
                return quoted(&column.name);
            }
            let mut names = (2..).map(|number| format!("{}_{number}", column.name));
            let name = names.find(|name| !used.contains(name)).unwrap_or_default();
            used.insert(name.clone());
            quoted(&name)
        })
        .collect();
    let objects = rows.iter().map(|row| {
        let fields = names
            .iter()
            .zip(kinds)
            .zip(row)
            .map(|((name, kind), cell)| {
                let value = match (kind, cell.as_deref()) {
                    (_, None) => "null".into(),
                    (Kind::Boolean, Some("t" | "true")) => "true".into(),
                    (Kind::Boolean, Some("f" | "false")) => "false".into(),
                    (Kind::Number, Some(text)) if is_exact_in_json(text) => text.to_owned(),
                    (_, Some(text)) => quoted(text),
                };
                format!("    {name}: {value}")
            });
        format!("  {{\n{}\n  }}", join(fields, ",\n"))
    });
    format!("[\n{}\n]\n", join(objects, ",\n"))
}

fn quoted(text: &str) -> String {
    Value::from(text).to_string()
}

/// JSON readers keep numbers as 64-bit floats: all digits survive up to 15 of them.
fn is_exact_in_json(text: &str) -> bool {
    let mantissa = text.split(['e', 'E']).next().unwrap_or_default();
    let digits: String = mantissa.chars().filter(char::is_ascii_digit).collect();
    let digits = digits.trim_start_matches('0');
    is_plain_number(text)
        && digits.len() <= 15
        && (digits.is_empty() || text.parse::<f64>().is_ok_and(f64::is_normal))
}

fn markdown(columns: &[Column], kinds: &[Kind], rows: &[Vec<Cell>]) -> String {
    let line = |cells: Vec<String>| format!("| {} |\n", cells.join(" | "));
    let mut text = line(columns.iter().map(|c| markdown_text(&c.name)).collect());
    let rule = |kind: &Kind| match kind {
        Kind::Number => "---:".to_owned(),
        _ => "---".to_owned(),
    };
    text += &line(kinds.iter().map(rule).collect());
    for row in rows {
        let cell = |cell: &Cell| match cell {
            Some(text) => markdown_text(text),
            None => "*NULL*".into(),
        };
        text += &line(row.iter().map(cell).collect());
    }
    text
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

fn markup(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

fn html(columns: &[Column], rows: &[Vec<Cell>]) -> String {
    let content = |text: &str| {
        markup(text)
            .replace("\r\n", "\n")
            .replace(['\n', '\r'], "<br>")
    };
    let names = columns
        .iter()
        .map(|column| format!("<th>{}</th>", content(&column.name)));
    let mut text = format!(
        "<table>\n<thead>\n<tr>{}</tr>\n</thead>\n<tbody>\n",
        join(names, "")
    );
    for row in rows {
        let cells = row.iter().map(|cell| match cell {
            Some(text) => format!("<td>{}</td>", content(text)),
            None => "<td><em>NULL</em></td>".into(),
        });
        text += &format!("<tr>{}</tr>\n", join(cells, ""));
    }
    text + "</tbody>\n</table>\n"
}

/// Names go in attributes: most are not valid names of elements.
fn xml(columns: &[Column], rows: &[Vec<Cell>]) -> String {
    let names: Vec<_> = columns
        .iter()
        .map(|column| xml_text(&column.name))
        .collect();
    let mut text = String::from("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<rows>\n");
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
    text + "</rows>\n"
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

    fn columns(names: &[&str]) -> Vec<Column> {
        let column = |name: &&str| Column {
            name: name.to_string(),
            type_name: String::new(),
        };
        names.iter().map(column).collect()
    }

    fn row(values: &[Option<&str>]) -> Vec<Cell> {
        values.iter().map(|v| v.map(str::to_owned)).collect()
    }

    #[test]
    fn csv_tells_null_from_empty_and_can_disarm_formulas() {
        let columns = columns(&["a", "b,\"c\""]);
        let rows = [row(&[None, Some("")]), row(&[Some("=1+1"), Some("x\ny")])];
        assert_eq!(
            csv(&columns, &rows, false),
            "a,\"b,\"\"c\"\"\"\n,\"\"\n=1+1,\"x\ny\"\n"
        );
        assert!(csv(&columns, &rows, true).contains("\n'=1+1,"));
        for text in ["=1", "+a", "-1+1", "@x", "\t=1", "-"] {
            assert!(is_formula(text), "{text}");
        }
        for text in ["-1.5", "+5", "a=1", "", "-2e10"] {
            assert!(!is_formula(text), "{text}");
        }
    }

    #[test]
    fn json_keeps_every_digit_and_every_column() {
        let columns = columns(&["n", "n", "n_2", "b"]);
        let kinds = [Kind::Number, Kind::Number, Kind::Text, Kind::Boolean];
        let rows = [
            row(&[Some("1.50"), Some("9007199254740993"), Some("1"), Some("t")]),
            row(&[Some("NaN"), Some("1e999"), None, Some("false")]),
        ];
        let text = json(&columns, &kinds, &rows);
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
        let columns = columns(&["user_id", "<b>"]);
        let rows = [
            row(&[Some("a|b\r\n_c_ \\"), None]),
            row(&[Some("<i>&\""), Some("\u{1}\n")]),
        ];
        let kinds = [Kind::Number, Kind::Text];
        assert_eq!(
            markdown(&columns, &kinds, &rows[..1]),
            "| user_id | \\<b\\> |\n| ---: | --- |\n| a\\|b<br>\\_c\\_ \\\\ | *NULL* |\n"
        );
        let html = html(&columns, &rows);
        assert!(html.contains("<th>&lt;b&gt;</th>"), "{html}");
        assert!(
            html.contains("<td>a|b<br>_c_ \\</td><td><em>NULL</em></td>"),
            "{html}"
        );
        let xml = xml(&columns, &rows);
        assert!(
            xml.contains("<column name=\"&lt;b&gt;\" null=\"true\"/>"),
            "{xml}"
        );
        assert!(xml.contains(">&lt;i&gt;&amp;&quot;</column>"), "{xml}");
        assert!(xml.contains(">\u{fffd}&#10;</column>"), "{xml}");
    }
}
