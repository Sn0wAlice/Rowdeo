//! Splits a file into statements. This is a convenience for running them one by one, never a
//! security check: read-only mode is enforced by the server.

/// Lexical rules that decide whether a `;` ends a statement.
#[derive(Debug, Clone, Copy, Default)]
pub struct Dialect {
    /// `\` escapes the next character in every quoted text. Otherwise only in `E'...'`.
    pub backslash_escapes: bool,
    /// `` `name` `` is a quoted identifier.
    pub backtick_quotes: bool,
    /// `/* /* */ */` is one comment.
    pub nested_comments: bool,
    /// `# text` and `#!text` are comments up to the end of the line.
    pub hash_comments: bool,
}

/// Statements of `sql`, trimmed, without their `;`. Those holding only comments are left out.
// ponytail: `BEGIN ATOMIC ... END` function bodies (PostgreSQL 14+) are cut at their inner `;`;
// track the BEGIN/END depth inside CREATE FUNCTION/PROCEDURE if someone needs them.
pub fn split_statements(sql: &str, dialect: Dialect) -> Vec<&str> {
    // Every delimiter is ASCII, so byte offsets always fall on character boundaries.
    let bytes = sql.as_bytes();
    let mut statements = vec![];
    let (mut start, mut at, mut has_code) = (0, 0, false);
    while at < bytes.len() {
        let rest = &bytes[at..];
        match bytes[at] {
            b';' => {
                if has_code {
                    statements.push(sql[start..at].trim());
                }
                at += 1;
                (start, has_code) = (at, false);
            }
            b'-' | b'#'
                if rest.starts_with(b"--")
                    || (dialect.hash_comments
                        && (rest.starts_with(b"# ") || rest.starts_with(b"#!"))) =>
            {
                at += rest.iter().position(|b| *b == b'\n').unwrap_or(rest.len());
            }
            b'/' if rest.starts_with(b"/*") => at += comment_len(rest, dialect.nested_comments),
            quote @ (b'\'' | b'"' | b'`') if quote != b'`' || dialect.backtick_quotes => {
                let escapes =
                    dialect.backslash_escapes || (quote == b'\'' && is_e_prefix(&bytes[..at]));
                at += quoted_len(rest, escapes);
                has_code = true;
            }
            b'$' if !at.checked_sub(1).is_some_and(|i| is_word(bytes[i])) => {
                at += dollar_quoted_len(rest).unwrap_or(1);
                has_code = true;
            }
            byte => {
                has_code |= !byte.is_ascii_whitespace();
                at += 1;
            }
        }
    }
    if has_code {
        statements.push(sql[start..].trim());
    }
    statements
}

fn is_word(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_' || byte >= 0x80
}

/// Whether the text before a quote ends with the `E` of `E'...'`, not with a name such as `date`.
fn is_e_prefix(before: &[u8]) -> bool {
    match before {
        [.., previous, b'e' | b'E'] => !is_word(*previous) && *previous != b'$',
        [b'e' | b'E'] => true,
        _ => false,
    }
}

fn comment_len(text: &[u8], nested: bool) -> usize {
    let (mut at, mut depth) = (2, 1);
    while at < text.len() {
        if text[at..].starts_with(b"*/") {
            depth -= 1;
            at += 2;
            if depth == 0 {
                return at;
            }
        } else if nested && text[at..].starts_with(b"/*") {
            depth += 1;
            at += 2;
        } else {
            at += 1;
        }
    }
    text.len()
}

/// A doubled quote needs no special case: it reads as two quoted texts side by side.
fn quoted_len(text: &[u8], escapes: bool) -> usize {
    let mut at = 1;
    while at < text.len() {
        match text[at] {
            b'\\' if escapes => at += 2,
            byte if byte == text[0] => return at + 1,
            _ => at += 1,
        }
    }
    text.len()
}

/// Length of `$tag$...$tag$`, or `None` when this `$` is something else, like `$1`.
fn dollar_quoted_len(text: &[u8]) -> Option<usize> {
    let tag_len = 2 + text[1..].iter().position(|b| !is_word(*b))?;
    if text[tag_len - 1] != b'$' || text[1].is_ascii_digit() {
        return None;
    }
    let tag = &text[..tag_len];
    let end = text[tag_len..].windows(tag_len).position(|w| w == tag);
    Some(end.map_or(text.len(), |end| tag_len + end + tag_len))
}

#[cfg(test)]
mod tests {
    use super::*;

    const POSTGRES: Dialect = Dialect {
        backslash_escapes: false,
        backtick_quotes: false,
        nested_comments: true,
        hash_comments: false,
    };
    const BACKSLASH: Dialect = Dialect {
        backslash_escapes: true,
        backtick_quotes: true,
        nested_comments: false,
        hash_comments: true,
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
