//! Splits a file into statements. This is a convenience for running them one by one, never a
//! security check: read-only mode is enforced by the server.

use crate::lex::{Dialect, Kind, tokens};

/// Statements of `sql`, trimmed, without their `;`. Those holding only comments are left out.
// ponytail: `BEGIN ATOMIC ... END` function bodies (PostgreSQL 14+) are cut at their inner `;`;
// track the BEGIN/END depth inside CREATE FUNCTION/PROCEDURE if someone needs them.
pub fn split_statements(sql: &str, dialect: Dialect) -> Vec<&str> {
    let mut statements = vec![];
    let (mut start, mut has_code) = (0, false);
    for token in tokens(sql, dialect) {
        if token.kind == Kind::Symbol && token.text == ";" {
            if has_code {
                statements.push(sql[start..token.at].trim());
            }
            (start, has_code) = (token.end(), false);
        } else {
            has_code |= token.is_code();
        }
    }
    if has_code {
        statements.push(sql[start..].trim());
    }
    statements
}

#[cfg(test)]
mod tests {
    use super::*;

    const POSTGRES: Dialect = Dialect {
        backslash_escapes: false,
        backtick_quotes: false,
        bracket_quotes: false,
        dollar_quotes: true,
        nested_comments: true,
        hash_comments: false,
        spaced_dashes: false,
    };
    const BACKSLASH: Dialect = Dialect {
        backslash_escapes: true,
        backtick_quotes: true,
        bracket_quotes: false,
        dollar_quotes: true,
        nested_comments: false,
        hash_comments: true,
        spaced_dashes: false,
    };

    #[test]
    fn splits_and_drops_empty_statements() {
        let sql = "select 1;\n-- only; a comment\n;; /* ; */ select 'é;🦀' ;\n";
        assert_eq!(
            split_statements(sql, POSTGRES),
            ["select 1", "/* ; */ select 'é;🦀'"]
        );
        assert!(split_statements(" -- nothing", POSTGRES).is_empty());
    }

    #[test]
    fn knows_hash_comments() {
        let sql = "select 1 # a ; b\n; #! c ;\nselect 2";
        assert_eq!(split_statements(sql, BACKSLASH).len(), 2);
        assert_eq!(
            split_statements("select 1 # 2; select 3", POSTGRES).len(),
            2
        );
    }

    #[test]
    fn keeps_quoted_semicolons() {
        for sql in [
            "select 'it''s; ok'",
            r#"select "a"";b""#,
            r"select E'\';'",
            r"select '\'",
            "do $$ begin; end $$",
            "do $a$ $$;$$ $b$ ; $a$",
            "select /* /* ; */ ; */ 1",
            "select 1 -- a ; b",
            "select 'unterminated ; ",
            "select $1, a$b",
        ] {
            assert_eq!(split_statements(sql, POSTGRES), [sql.trim()], "{sql}");
        }
        // The backslash is an ordinary character here: the text ends before the `;`.
        assert_eq!(
            split_statements(r"select date'\'; select 2", POSTGRES).len(),
            2
        );
        assert_eq!(split_statements("select $1; select $2", POSTGRES).len(), 2);
    }

    #[test]
    fn follows_the_dialect() {
        for sql in [r"select '\';'", "select `a;b`", r"select `a\`;b`"] {
            assert_eq!(split_statements(sql, BACKSLASH), [sql], "{sql}");
        }
        assert_eq!(split_statements("/* /* */ select 1; 2", BACKSLASH).len(), 2);
    }
}
