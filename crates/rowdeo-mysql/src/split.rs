//! Cuts a file into statements like the `mysql` command does. The splitter of the core does not
//! know `DELIMITER`, takes `1--1` for a comment and `#x` for code, and leaves out the `/*! ... */`
//! that the dumps are made of.

/// Statements of `sql`, trimmed, without their delimiter. Those holding only comments are left out.
// ponytail: the server may change what `\` and `"` mean (NO_BACKSLASH_ESCAPES, ANSI_QUOTES). Read
// its sql_mode if someone needs them.
pub fn statements(sql: &str) -> Vec<&str> {
    // Every special character is ASCII, so byte offsets always fall on character boundaries.
    let bytes = sql.as_bytes();
    let mut statements = vec![];
    let mut delimiter: &[u8] = b";";
    let (mut start, mut at, mut has_code) = (0, 0, false);
    while at < bytes.len() {
        let rest = &bytes[at..];
        if !has_code && let Some(new) = new_delimiter(sql, at) {
            delimiter = new;
            at += line_len(rest);
            start = at;
        } else if rest.starts_with(delimiter) {
            if has_code {
                statements.push(sql[start..at].trim());
            }
            at += delimiter.len();
            (start, has_code) = (at, false);
        } else if is_line_comment(rest) {
            at += line_len(rest);
        } else if rest.starts_with(b"/*") {
            // The server runs what is in these two.
            has_code |= rest.starts_with(b"/*!") || rest.starts_with(b"/*M!");
            let end = rest[2..].windows(2).position(|end| end == b"*/");
            at += end.map_or(rest.len(), |end| end + 4);
        } else {
            has_code |= !rest[0].is_ascii_whitespace();
            at += match rest[0] {
                b'\'' | b'"' | b'`' => quoted_len(rest),
                _ => 1,
            };
        }
    }
    if has_code {
        statements.push(sql[start..].trim());
    }
    statements
}

/// `DELIMITER //`, alone on its line: a command of the client, which the server does not know.
fn new_delimiter(sql: &str, at: usize) -> Option<&[u8]> {
    let line_start = sql[..at].rfind('\n').map_or(0, |end| end + 1);
    if !sql[line_start..at].trim().is_empty() {
        return None;
    }
    let mut words = sql[at..].lines().next()?.split_ascii_whitespace();
    let word = words.next()?;
    // Not before the word itself, or each space in front of it would do.
    if !sql[at..].starts_with(word) || !word.eq_ignore_ascii_case("delimiter") {
        return None;
    }
    words.next().map(str::as_bytes)
}

fn is_line_comment(text: &[u8]) -> bool {
    match text {
        [b'#', ..] | [b'-', b'-'] => true,
        // `1--1` is a number less a negative one.
        [b'-', b'-', next, ..] => next.is_ascii_whitespace() || next.is_ascii_control(),
        _ => false,
    }
}

fn line_len(text: &[u8]) -> usize {
    text.iter()
        .position(|byte| *byte == b'\n')
        .unwrap_or(text.len())
}

/// A doubled quote needs no special case: it reads as two quoted texts side by side.
fn quoted_len(text: &[u8]) -> usize {
    let mut at = 1;
    while at < text.len() {
        match text[at] {
            b'\\' if text[0] != b'`' => at += 2,
            byte if byte == text[0] => return at + 1,
            _ => at += 1,
        }
    }
    text.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_and_drops_empty_statements() {
        let sql = "select 1;\n-- only; a comment\n;; /* ; */ select 'é;🦀' ;\n# end";
        assert_eq!(statements(sql), ["select 1", "/* ; */ select 'é;🦀'"]);
        assert!(statements(" -- nothing").is_empty());
        assert!(statements("--").is_empty());
    }

    #[test]
    fn keeps_quoted_semicolons() {
        for sql in [
            "select 'it''s; ok'",
            r"select 'it\'s; ok'",
            r#"select "a"";\";b""#,
            r"select `a``;\`",
            "select 1 #a ; b",
            "select 1 -- a ; b",
            "select 1 /* ; */",
            "select 'unterminated ; ",
            r"select 'unterminated \",
            "/*!40101 SET NAMES utf8mb4 */",
            "/*M!100100 SELECT 1 */",
            "select $$, a$b",
        ] {
            assert_eq!(statements(sql), [sql.trim()], "{sql}");
        }
        assert_eq!(statements("select 1--1; select 2").len(), 2);
        assert_eq!(statements("select $$; select $$").len(), 2);
        assert_eq!(statements("/* /* */ select 1; 2").len(), 2);
    }

    #[test]
    fn knows_delimiter() {
        let sql = "select 1;\n  delimiter //\ncreate procedure p() begin select 1; end //\r\n\
            DELIMITER ;\r\nselect 2; select 3";
        let expected = [
            "select 1",
            "create procedure p() begin select 1; end",
            "select 2",
            "select 3",
        ];
        assert_eq!(statements(sql), expected);
        // Only a command at the start of a line.
        assert_eq!(statements("select 1 as delimiter ;").len(), 1);
        assert_eq!(statements("delimiter").len(), 1);
    }
}
