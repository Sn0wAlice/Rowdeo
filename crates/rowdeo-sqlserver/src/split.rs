//! Cuts a file into statements like the tools of Microsoft do, and a bit more. The splitter of the
//! core knows neither `GO` nor `[names]`.

/// `GO 100000000` is more likely a mistake than a wish.
const MOST_TIMES: usize = 100_000;

/// `GO`, alone on its line, ends a batch, and `GO 3` runs it three times. In a batch, `;` ends a
/// statement, except in those that only make sense whole: a variable lives as long as its batch.
// ponytail: `BEGIN TRAN` with `;` runs one statement at a time, but `BEGIN TRY` and blocks keep the
// whole batch in one piece, and so do all the statements around them.
pub fn statements(sql: &str) -> Vec<&str> {
    // Every special character is ASCII, so byte offsets always fall on character boundaries.
    let bytes = sql.as_bytes();
    let mut statements = vec![];
    let mut batch = Batch::default();
    let mut at = 0;
    while at < bytes.len() {
        let rest = &bytes[at..];
        if let Some(times) = separator(sql, at) {
            statements.extend(batch.end(sql, at).repeat(times));
            at += line_len(rest);
            batch = Batch::from(at);
        } else if rest.starts_with(b"--") {
            at += line_len(rest);
        } else if rest.starts_with(b"/*") {
            at += comment_len(rest);
        } else {
            let length = match rest[0] {
                b'\'' => quoted_len(rest, b'\''),
                b'"' => quoted_len(rest, b'"'),
                b'[' => quoted_len(rest, b']'),
                byte if is_word(byte) => {
                    let length = rest.iter().position(|b| !is_word(*b));
                    let length = length.unwrap_or(rest.len());
                    batch.word(&sql[at..at + length]);
                    length
                }
                b';' => {
                    batch.cut(sql, at);
                    1
                }
                _ => 1,
            };
            if rest[0] != b';' {
                batch.has_code |= !rest[0].is_ascii_whitespace();
                if !is_word(rest[0]) && !rest[0].is_ascii_whitespace() {
                    batch.before = Before::Other;
                }
            }
            at += length;
        }
    }
    statements.extend(batch.end(sql, sql.len()));
    statements
}

/// What comes just before a word, as far as it matters.
#[derive(Default, Clone, Copy, PartialEq, Eq)]
enum Before {
    #[default]
    Start,
    Begin,
    /// CREATE, or CREATE OR ALTER.
    Create,
    Other,
}

#[derive(Default)]
struct Batch<'a> {
    start: usize,
    statement: usize,
    statements: Vec<&'a str>,
    /// More than comments, since the last `;`.
    has_code: bool,
    is_whole: bool,
    before: Before,
}

impl<'a> Batch<'a> {
    fn from(start: usize) -> Self {
        Self {
            start,
            statement: start,
            ..Self::default()
        }
    }

    fn word(&mut self, word: &str) {
        let is = |words: &[&str]| words.iter().any(|w| word.eq_ignore_ascii_case(w));
        let block = self.before == Before::Begin
            && !is(&[
                "tran",
                "transaction",
                "distributed",
                "dialog",
                "conversation",
            ]);
        self.is_whole |= block;
        self.before = match self.before {
            _ if is(&["begin"]) => Before::Begin,
            _ if is(&["create", "alter"]) => Before::Create,
            Before::Create if is(&["or"]) => Before::Create,
            Before::Create if is(&["proc", "procedure", "function", "trigger"]) => {
                self.is_whole = true;
                Before::Other
            }
            _ => Before::Other,
        };
        self.is_whole |= is(&["declare", "if", "while", "goto"]);
    }

    fn cut(&mut self, sql: &'a str, at: usize) {
        if self.has_code {
            let statement = sql[self.statement..at].trim();
            self.statements.push(statement);
        }
        (self.statement, self.has_code, self.before) = (at + 1, false, Before::Start);
    }

    fn end(mut self, sql: &'a str, at: usize) -> Vec<&'a str> {
        self.cut(sql, at);
        if self.is_whole {
            return vec![sql[self.start..at].trim()];
        }
        self.statements
    }
}

/// How many times the batch before `at` runs, if a separator starts there.
fn separator(sql: &str, at: usize) -> Option<usize> {
    let rest = &sql.as_bytes()[at..];
    if !rest.get(..2)?.eq_ignore_ascii_case(b"go") {
        return None;
    }
    let line_start = sql[..at].rfind('\n').map_or(0, |end| end + 1);
    if !sql[line_start..at].trim().is_empty() {
        return None;
    }
    let line = &sql[at + 2..at + line_len(rest)];
    let line = line.split_once("--").map_or(line, |(line, _)| line);
    if line.trim().is_empty() {
        return Some(1);
    }
    let times = line.strip_prefix([' ', '\t'])?.trim().parse().ok()?;
    (times <= MOST_TIMES).then_some(times)
}

fn is_word(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'@' | b'#' | b'$') || byte >= 0x80
}

fn line_len(text: &[u8]) -> usize {
    text.iter()
        .position(|byte| *byte == b'\n')
        .unwrap_or(text.len())
}

/// Comments hold others.
fn comment_len(text: &[u8]) -> usize {
    let (mut at, mut depth) = (2, 1);
    while at < text.len() {
        match &text[at..] {
            [b'*', b'/', ..] => {
                (at, depth) = (at + 2, depth - 1);
                if depth == 0 {
                    return at;
                }
            }
            [b'/', b'*', ..] => (at, depth) = (at + 2, depth + 1),
            _ => at += 1,
        }
    }
    text.len()
}

/// Up to `end`, which is doubled inside.
fn quoted_len(text: &[u8], end: u8) -> usize {
    let mut at = 1;
    while at < text.len() {
        match (text[at] == end, text.get(at + 1)) {
            (true, Some(next)) if *next == end => at += 2,
            (true, _) => return at + 1,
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
        let sql = "select 1;\n-- only; a comment\n;; /* ; */ select 'é;🦀' ;\n--end";
        assert_eq!(statements(sql), ["select 1", "/* ; */ select 'é;🦀'"]);
        assert!(statements(" -- nothing\nGO\nGO").is_empty());
        for sql in [
            "select 'it''s; ok', N'a;\\'",
            "select [a]];b], \"a\"\";b\"",
            "select 1 -- a ; b",
            "select 1 /* /* ; */ ; */",
            "select 'unterminated ; ",
            "select 'a\nGO\nb'",
            "select 1 /*\nGO\n*/",
            "select go\n, goal from t",
        ] {
            assert_eq!(statements(sql), [sql.trim()], "{sql}");
        }
    }

    #[test]
    fn go_ends_a_batch() {
        let sql =
            "select 1; select 2\ngo\r\n  GO -- again\ncreate view v as select 3\nGo 2\nselect 4";
        let view = "create view v as select 3";
        assert_eq!(
            statements(sql),
            ["select 1", "select 2", view, view, "select 4"]
        );
        assert_eq!(statements("select 1\nGO 0\nselect 2"), ["select 2"]);
        assert_eq!(statements("select 1\nGO 100000000").len(), 1);
        assert_eq!(statements("select 1 as go\nGO5\n").len(), 1);
    }

    #[test]
    fn keeps_whole_what_only_makes_sense_whole() {
        for sql in [
            "declare @a int = 1; select @a;",
            "create or alter procedure p as select 1; select 2;",
            "begin try; select 1; end try begin catch; throw; end catch",
            "if 1 = 1 begin select 1; select 2; end",
            "select 1; while 1 = 1 select 2; break",
        ] {
            let twice = format!("{sql}\nGO\n{sql}");
            assert_eq!(statements(&twice), [sql, sql], "{sql}");
        }
        let sql = "begin tran; create table [declare] (a int); insert t values ('if'); commit";
        assert_eq!(statements(sql).len(), 4);
    }
}
