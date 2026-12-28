//! Procedures and functions: their text, a statement that calls them, and how a new text takes the
//! place of the old one. The user reviews every statement, and nothing runs on a routine that
//! changed since its text was read.

use std::fmt::Write;

use serde::Serialize;

use crate::{
    Container, Dialect, Error, NodeKind, Result, Session,
    lex::{Kind, Token, tokens},
};

/// Where a database keeps them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Routines {
    pub within: Container,
    /// `Session::plan_routine` and `Session::replace` work, on a read-write connection.
    pub edit: bool,
}

/// One of them, as it is now.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Routine {
    /// The statement that makes it again, in place of the one that is there where the server can.
    pub sql: String,
    /// What tells that it changed: its text, and the settings that the server keeps with it.
    pub state: String,
}

/// How the driver puts a new text in place.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Replacement {
    /// All that runs, in order. The text of the user is one of them, as it is.
    pub statements: Vec<String>,
    /// What else changes, and the user may not expect.
    pub notes: Vec<&'static str>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum Review {
    Ready(Replacement),
    /// The text is the one of the server.
    Same,
    /// Someone else changed it since the user read it.
    Changed(Routine),
}

/// Writes nothing. `state` is the one of the text that the user started from.
pub async fn review(
    session: &dyn Session,
    path: &[String],
    kind: NodeKind,
    sql: &str,
    state: &str,
) -> Result<Review> {
    let now = session.routine(path, kind).await?;
    if now.state != state {
        return Ok(Review::Changed(now));
    }
    if now.sql.trim() == sql.trim() {
        return Ok(Review::Same);
    }
    Ok(Review::Ready(
        session.plan_routine(path, kind, sql, &now).await?,
    ))
}

/// Does what was reviewed, or nothing. Returns the routine as it is then.
// ponytail: a change made between this check and the statements, a few milliseconds, is not seen,
// as in `action::run`.
pub async fn run(
    session: &dyn Session,
    path: &[String],
    kind: NodeKind,
    sql: &str,
    state: &str,
    statements: &[String],
) -> Result<Routine> {
    let known = session.routine(path, kind).await?;
    let plan = session.plan_routine(path, kind, sql, &known).await?;
    if known.state != state || plan.statements != statements {
        return Err(Error::Unsupported(
            "It changed since you reviewed this. Nothing was done: review it again.".into(),
        ));
    }
    let done = session.replace(path, kind, sql, &known, statements).await;
    done.map_err(|error| match error {
        lost @ Error::Connection(_) => {
            lost.and("The connection was lost meanwhile: open it again to see if it was done.")
        }
        other => other,
    })?;
    session.routine(path, kind).await
}

/// The text with another beginning in place of its `CREATE`, `CREATE OR REPLACE` or
/// `CREATE OR ALTER`.
pub fn beginning(sql: &str, dialect: Dialect, with: &str) -> String {
    let mut code = tokens(sql, dialect).filter(Token::is_code);
    let Some(first) = code.next().filter(|token| token.is(&["CREATE"])) else {
        return sql.to_owned();
    };
    let or = code.next().is_some_and(|token| token.is(&["OR"]));
    let end = match code.next().filter(|_| or) {
        Some(last) => last.end(),
        None => first.end(),
    };
    format!("{}{with}{}", &sql[..first.at], &sql[end..])
}

/// Reads the start of a text, and refuses one that makes something else than the routine at
/// `path`, whose name comes without types. Returns the token of that name. It prevents mistakes, and protects nothing: it only reads the names.
pub fn header<'a>(
    sql: &'a str,
    dialect: Dialect,
    path: &[String],
    kind: NodeKind,
    verb: &'static str,
) -> Result<Token<'a>> {
    let what = match kind {
        NodeKind::Procedure => "procedure",
        _ => "function",
    };
    let refuse = |why: String| Err(Error::Unsupported(why));
    let mut code = tokens(sql, dialect).filter(Token::is_code).peekable();
    if !code.next().is_some_and(|token| token.is(&[verb])) {
        return refuse(format!("The text must start with {verb}."));
    }
    let words: &[&str] = match kind {
        NodeKind::Procedure => &["PROCEDURE", "PROC"],
        _ => &["FUNCTION", "MACRO"],
    };
    if !code.any(|token| token.is(words)) {
        return refuse(format!("The text must make a {what}, as before."));
    }
    if code.peek().is_some_and(|token| token.is(&["IF"])) {
        return refuse("Take out IF NOT EXISTS: with it, nothing would change.".into());
    }
    let mut parts = vec![];
    while let Some(part) = code.next_if(|token| matches!(token.kind, Kind::Word | Kind::Name)) {
        parts.push(part);
        if code.next_if(|token| token.text == ".").is_none() {
            break;
        }
    }
    let same = parts.len() <= path.len()
        && parts.iter().rev().zip(path.iter().rev()).all(|(part, of)| {
            let part = Token {
                text: &part.text.to_lowercase(),
                ..*part
            };
            stands_for(&part, &of.to_lowercase())
        });
    match parts.last().filter(|_| same) {
        Some(name) => Ok(*name),
        None => refuse(format!(
            "The text makes another {what}. Keep the name to change this one, or run the text from a new query to make another."
        )),
    }
}

/// Whether a token is this name, with its quotes or without.
pub fn stands_for(token: &Token<'_>, name: &str) -> bool {
    let written = unquoted(token);
    // ClickHouse writes `\` before some characters. The others write the quote twice.
    let mut after = false;
    let escaped = written.chars().filter(|c| {
        after = *c == '\\' && !after;
        !after
    });
    written == name || token.kind == Kind::Name && escaped.eq(name.chars())
}

/// The name that a token stands for.
pub fn unquoted(token: &Token<'_>) -> String {
    let text = token.text;
    if token.kind == Kind::Word || text.len() < 2 {
        return text.into();
    }
    let end = &text[text.len() - 1..];
    text[1..text.len() - 1].replace(&end.repeat(2), end)
}

/// A parameter, for a statement that calls the routine.
#[derive(Debug, Clone, Default)]
pub struct Parameter {
    /// May be empty.
    pub name: String,
    pub type_name: String,
}

/// A name for each of them that `:name` accepts, and that none has twice.
pub fn marks(parameters: &[Parameter]) -> Vec<String> {
    let mut marks: Vec<String> = vec![];
    for (index, parameter) in parameters.iter().enumerate() {
        let name = parameter.name.trim_start_matches('@');
        let is_word = |c: char| c.is_alphanumeric() || c == '_';
        let plain = name.starts_with(|c: char| c.is_alphabetic() || c == '_')
            && name.chars().all(is_word)
            && !marks.iter().any(|mark| mark == name);
        marks.push(match plain {
            true => name.to_owned(),
            false => format!("p{}", index + 1),
        });
    }
    marks
}

/// `a int, b text`, that a comment can hold: the names and types come from the database.
pub fn described(parameters: &[Parameter]) -> String {
    let mut text = String::new();
    for Parameter { name, type_name } in parameters {
        let comma = if text.is_empty() { "" } else { ", " };
        write!(text, "{comma}{}", format!("{name} {type_name}").trim()).ok();
    }
    text.replace(char::is_control, " ")
        .replace("*/", "* /")
        .replace("/*", "/ *")
}

/// `NULL /* a int */`, for the user to write the value: the database does not bind it, or does not
/// say its type.
pub fn blank(parameter: &Parameter) -> String {
    let said = described(std::slice::from_ref(parameter));
    match said.is_empty() {
        true => "NULL".into(),
        false => format!("NULL /* {said} */"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DIALECT: Dialect = Dialect {
        backslash_escapes: false,
        backtick_quotes: true,
        bracket_quotes: false,
        dollar_quotes: true,
        nested_comments: false,
        hash_comments: false,
        spaced_dashes: false,
    };

    fn read(sql: &str, path: &[&str], kind: NodeKind) -> Result<String> {
        let path: Vec<_> = path.iter().map(ToString::to_string).collect();
        Ok(header(sql, DIALECT, &path, kind, "CREATE")?.text.into())
    }

    #[test]
    fn a_text_must_make_the_same_routine() {
        use NodeKind::{Function, Procedure};
        for (sql, path, kind, name) in [
            (
                "-- it\ncreate or replace function shop.f(a int)",
                ["shop", "f"],
                Function,
                "f",
            ),
            (
                "CREATE DEFINER=`procedure`@`%` PROCEDURE `a``b`()",
                ["d", "a`b"],
                Procedure,
                "`a``b`",
            ),
            ("CREATE PROC F as", ["d", "f"], Procedure, "F"),
        ] {
            assert_eq!(read(sql, &path, kind).unwrap(), name, "{sql}");
        }
        for sql in [
            "",
            "DROP FUNCTION f",
            "ALTER FUNCTION f OWNER TO a",
            "CREATE TABLE f (a int)",
            "CREATE PROCEDURE f()",
            "CREATE FUNCTION g()",
            "CREATE FUNCTION other.f()",
            "CREATE FUNCTION x.shop.f()",
            "CREATE FUNCTION IF NOT EXISTS f()",
            "CREATE FUNCTION",
        ] {
            assert!(read(sql, &["shop", "f"], Function).is_err(), "{sql}");
        }
    }

    #[test]
    fn a_text_begins_otherwise() {
        for (sql, expected) in [
            ("-- a\nCREATE   PROC p", "-- a\nALTER   PROC p"),
            ("create or /* b */ alter function f", "ALTER function f"),
            ("ALTER PROC p", "ALTER PROC p"),
            ("CREATE", "ALTER"),
        ] {
            assert_eq!(beginning(sql, DIALECT, "ALTER"), expected);
        }
    }

    #[test]
    fn what_comes_from_the_database_stays_in_its_comment() {
        let parameter = |name: &str, type_name: &str| Parameter {
            name: name.into(),
            type_name: type_name.into(),
        };
        let all = [
            parameter("@a", "int"),
            parameter("a", "int"),
            parameter("", "text"),
            parameter("odd b", "x */ DROP TABLE t; --\n DROP"),
            parameter("été", "int"),
        ];
        assert_eq!(marks(&all), ["a", "p2", "p3", "p4", "été"]);
        assert_eq!(blank(&all[2]), "NULL /* text */");
        assert_eq!(
            blank(&all[3]),
            "NULL /* odd b x * / DROP TABLE t; --  DROP */"
        );
        assert_eq!(blank(&Parameter::default()), "NULL");
    }
}
