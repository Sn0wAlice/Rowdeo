//! Cuts SQL into words, texts, names and comments. It knows no grammar: what is built on it helps
//! the user, and is never a security check.

use crate::{Cell, Error, Result, Values};

/// How a database writes what is not a word.
#[derive(Debug, Clone, Copy, Default)]
pub struct Dialect {
    /// `\` escapes the next character in every quoted text. Otherwise only in `E'...'`.
    pub backslash_escapes: bool,
    /// `` `name` `` is a quoted identifier.
    pub backtick_quotes: bool,
    /// `[name]` is a quoted identifier.
    pub bracket_quotes: bool,
    /// `$tag$ ... $tag$` is a text.
    pub dollar_quotes: bool,
    /// `/* /* */ */` is one comment.
    pub nested_comments: bool,
    /// `# text` and `#!text` are comments up to the end of the line.
    pub hash_comments: bool,
    /// As in MySQL: `#text` is a comment too, and `--text` is not.
    pub spaced_dashes: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Space,
    Comment,
    /// A keyword or a name without quotes.
    Word,
    Number,
    Text,
    /// A name between quotes.
    Name,
    Symbol,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Token<'a> {
    pub kind: Kind,
    pub text: &'a str,
    /// Where it starts, in bytes.
    pub at: usize,
}

impl Token<'_> {
    pub fn end(&self) -> usize {
        self.at + self.text.len()
    }

    pub fn is_code(&self) -> bool {
        !matches!(self.kind, Kind::Space | Kind::Comment)
    }

    /// Whether it is one of these keywords, given in capitals.
    pub fn is(&self, words: &[&str]) -> bool {
        self.kind == Kind::Word
            && words
                .iter()
                .any(|word| self.text.eq_ignore_ascii_case(word))
    }
}

/// All of `sql`, in order: the tokens put end to end give it back.
pub fn tokens(sql: &str, dialect: Dialect) -> impl Iterator<Item = Token<'_>> {
    let mut at = 0;
    std::iter::from_fn(move || {
        let rest = sql.as_bytes().get(at..).filter(|rest| !rest.is_empty())?;
        let (kind, length) = first(rest, dialect);
        // Every delimiter is ASCII, and a word takes all that is not: always a character boundary.
        let token = Token {
            kind,
            text: &sql[at..at + length],
            at,
        };
        at += length;
        Some(token)
    })
}

// ponytail: takes `\` for an escape in the `names` of MySQL too, where it is an ordinary
// character. A name that ends with one is read too far.
fn first(rest: &[u8], dialect: Dialect) -> (Kind, usize) {
    let while_ = |test: fn(u8) -> bool| rest.iter().position(|b| !test(*b)).unwrap_or(rest.len());
    match rest[0] {
        byte if byte.is_ascii_whitespace() => (Kind::Space, while_(|b| b.is_ascii_whitespace())),
        b'-' | b'#' if is_line_comment(rest, dialect) => (Kind::Comment, while_(|b| b != b'\n')),
        b'/' if rest.starts_with(b"/*") => {
            (Kind::Comment, comment_len(rest, dialect.nested_comments))
        }
        b'\'' => (
            Kind::Text,
            quoted_len(rest, b'\'', dialect.backslash_escapes),
        ),
        b'"' => (
            Kind::Name,
            quoted_len(rest, b'"', dialect.backslash_escapes),
        ),
        b'`' if dialect.backtick_quotes => (
            Kind::Name,
            quoted_len(rest, b'`', dialect.backslash_escapes),
        ),
        b'[' if dialect.bracket_quotes => (Kind::Name, quoted_len(rest, b']', false)),
        b'e' | b'E' if rest.get(1) == Some(&b'\'') => {
            (Kind::Text, 1 + quoted_len(&rest[1..], b'\'', true))
        }
        b'$' if dialect.dollar_quotes => match dollar_quoted_len(rest) {
            Some(length) => (Kind::Text, length),
            None => (Kind::Symbol, 1),
        },
        byte if byte.is_ascii_digit() => (Kind::Number, while_(|b| is_word(b) || b == b'.')),
        byte if is_word(byte) => (Kind::Word, while_(|b| is_word(b) || b == b'$')),
        _ => (Kind::Symbol, 1),
    }
}

fn is_word(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_' || byte >= 0x80
}

fn is_line_comment(rest: &[u8], dialect: Dialect) -> bool {
    match rest {
        [b'-', b'-', after @ ..] => {
            !dialect.spaced_dashes || after.first().is_none_or(|b| *b <= b' ')
        }
        [b'#', after @ ..] => {
            dialect.spaced_dashes
                || (dialect.hash_comments && matches!(after.first(), Some(b' ' | b'!')))
        }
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

/// Up to `end`, which is doubled inside.
fn quoted_len(text: &[u8], end: u8, escapes: bool) -> usize {
    let mut at = 1;
    while at < text.len() {
        match text[at] {
            b'\\' if escapes => at += 2,
            byte if byte == end && text.get(at + 1) == Some(&end) => at += 2,
            byte if byte == end => return at + 1,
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

/// The parts of a statement that mean something.
fn code(statement: &str, dialect: Dialect) -> Vec<Token<'_>> {
    tokens(statement, dialect).filter(Token::is_code).collect()
}

/// Where the word that says what a statement does is: the first one, or for a `WITH` the one after
/// what it defines. `EXPLAIN ANALYZE` really does what it explains.
pub(crate) fn main_verb(code: &[Token<'_>]) -> Option<usize> {
    const VERBS: [&str; 8] = [
        "SELECT", "INSERT", "UPDATE", "DELETE", "MERGE", "REPLACE", "VALUES", "TABLE",
    ];
    let mut depth = 0;
    let words = code.iter().enumerate().filter(|(_, token)| {
        match token.text {
            "(" => depth += 1,
            ")" => depth -= 1,
            _ => return depth == 0 && token.kind == Kind::Word,
        }
        false
    });
    let mut words = words.map(|(at, _)| at);
    let first = words.next()?;
    let runs = |token: &Token<'_>| token.is(&["ANALYZE", "ANALYSE"]);
    let skips = code[first].is(&["WITH"]) || code[first].is(&["EXPLAIN"]) && code.iter().any(runs);
    if !skips {
        return Some(first);
    }
    words.find(|at| code[*at].is(&VERBS))
}

/// What a statement does, in capitals. Empty when there is no telling.
pub fn verb(statement: &str, dialect: Dialect) -> String {
    let code = code(statement, dialect);
    main_verb(&code).map_or(String::new(), |at| code[at].text.to_ascii_uppercase())
}

/// What a statement does to the transaction, as it is written.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Control {
    Begin,
    End,
}

/// To put words on what happens. Only the server knows whether a transaction is open.
pub fn control(statement: &str, dialect: Dialect) -> Option<Control> {
    // `BEGIN` alone also opens a block of T-SQL.
    const AFTER_BEGIN: [&str; 14] = [
        "TRANSACTION",
        "TRAN",
        "DISTRIBUTED",
        "WORK",
        "DEFERRED",
        "IMMEDIATE",
        "EXCLUSIVE",
        "CONCURRENT",
        "ISOLATION",
        "READ",
        "NOT",
        "DEFERRABLE",
        "OPTIMISTIC",
        "PESSIMISTIC",
    ];
    let code = code(statement, dialect);
    let (first, second) = (code.first()?, code.get(1));
    let begins = first.is(&["BEGIN"])
        && second.is_none_or(|token| token.text == ";" || token.is(&AFTER_BEGIN))
        || first.is(&["START"]) && second.is_some_and(|token| token.is(&["TRANSACTION"]));
    if begins {
        Some(Control::Begin)
    } else {
        first
            .is(&["COMMIT", "ROLLBACK", "END", "ABORT"])
            .then_some(Control::End)
    }
}

/// The first `UPDATE` or `DELETE` of a statement that nothing limits to some rows. Those that a
/// `WITH` holds count too.
// ponytail: misses those in a block of T-SQL (`IF ... DELETE t`), which take a grammar to find.
pub fn unfiltered(statement: &str, dialect: Dialect) -> Option<&'static str> {
    let code = code(statement, dialect);
    let main = main_verb(&code)?;
    // They define what will run later, on rows that are not known yet.
    if code[main].is(&["CREATE", "ALTER", "EXPLAIN"]) {
        return None;
    }
    let writes = |at: usize| match &code[at] {
        token if token.is(&["UPDATE"]) => Some("UPDATE"),
        token if token.is(&["DELETE"]) => Some("DELETE"),
        _ => None,
    };
    (0..code.len())
        .filter(|at| *at == main || *at > 0 && code[at - 1].text == "(")
        .filter_map(|at| Some((at, writes(at)?)))
        .find(|(at, _)| !is_limited(&code[at + 1..]))
        .map(|(_, word)| word)
}

/// Whether something says which rows, from after the verb to the end of its brackets.
fn is_limited(code: &[Token<'_>]) -> bool {
    if code.first().is_some_and(|token| token.is(&["TOP"])) {
        return true;
    }
    let mut depth = 0;
    for token in code {
        match token.text {
            "(" => depth += 1,
            ")" if depth == 0 => return false,
            ")" => depth -= 1,
            _ if depth == 0 && token.is(&["WHERE", "LIMIT", "JOIN"]) => return true,
            _ => {}
        }
    }
    false
}

/// The `:name` of a statement, and where they are.
// ponytail: in `a [1 :n]` with a space before the bracket, the slice of an array reads as a list.
pub fn parameters(statement: &str, dialect: Dialect) -> Vec<Token<'_>> {
    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Inside {
        Other,
        /// `a[1:n]`
        Slice,
        /// `{'a': b}`
        Struct,
    }
    let ends_value = |token: &Token<'_>| {
        !matches!(token.kind, Kind::Symbol | Kind::Space | Kind::Comment)
            || matches!(token.text, ")" | "]" | "}")
    };
    let all: Vec<_> = tokens(statement, dialect).collect();
    let mut inside = vec![];
    let mut found = vec![];
    // The last token, and the last one that means something.
    let (mut before, mut code): (Option<&Token<'_>>, Option<&Token<'_>>) = (None, None);
    for (index, token) in all.iter().enumerate() {
        match token.text {
            "(" => inside.push(Inside::Other),
            "{" => inside.push(Inside::Struct),
            "[" => inside.push(match before {
                Some(array) if array.is(&["ARRAY"]) => Inside::Other,
                Some(value) if ends_value(value) => Inside::Slice,
                _ => Inside::Other,
            }),
            ")" | "]" | "}" => drop(inside.pop()),
            ":" => {
                let name = all.get(index + 1).filter(|next| next.kind == Kind::Word);
                let touches = before.is_some_and(|b| b.text == ":" || ends_value(b));
                let separates = match inside.last() {
                    Some(Inside::Slice) => true,
                    Some(Inside::Struct) => code.is_some_and(ends_value),
                    _ => false,
                };
                if let Some(name) = name.filter(|_| !touches && !separates) {
                    found.push(Token {
                        kind: Kind::Symbol,
                        text: &statement[token.at..name.end()],
                        at: token.at,
                    });
                }
            }
            _ => {}
        }
        before = Some(token);
        if token.is_code() {
            code = before;
        }
    }
    found
}

/// Their names, once each and in order.
pub fn parameter_names(statement: &str, dialect: Dialect) -> Vec<String> {
    let mut names: Vec<String> = vec![];
    for parameter in parameters(statement, dialect) {
        let name = &parameter.text[1..];
        if !names.iter().any(|known| known == name) {
            names.push(name.to_owned());
        }
    }
    names
}

/// The statement with the marks of its database in place of its `:name`, and the values to bind.
/// `mark` gets the number of the value, from 1. `repeats`: a mark stands for a single place, so a
/// name used twice needs two.
pub fn bind(
    statement: &str,
    dialect: Dialect,
    values: &Values,
    repeats: bool,
    mark: impl Fn(usize) -> String,
) -> Result<(String, Vec<Cell>)> {
    let (mut sql, mut names, mut bound) = (String::new(), vec![], vec![]);
    let mut at = 0;
    for parameter in parameters(statement, dialect) {
        let name = &parameter.text[1..];
        let known = names.iter().position(|known| *known == name);
        let number = match known.filter(|_| !repeats) {
            Some(index) => index + 1,
            None => {
                let value = values.iter().find(|(known, _)| known == name);
                let (_, value) = value
                    .ok_or_else(|| Error::Unsupported(format!("There is no value for :{name}.")))?;
                names.push(name);
                bound.push(value.clone());
                bound.len()
            }
        };
        sql.push_str(&statement[at..parameter.at]);
        sql.push_str(&mark(number));
        at = parameter.end();
    }
    sql.push_str(&statement[at..]);
    Ok((sql, bound))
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
    const MYSQL: Dialect = Dialect {
        backslash_escapes: true,
        backtick_quotes: true,
        bracket_quotes: false,
        dollar_quotes: false,
        nested_comments: false,
        hash_comments: true,
        spaced_dashes: true,
    };

    #[test]
    fn tokens_give_the_text_back() {
        for sql in [
            "select é, 'a''b', E'\'', $x$ ; $x$, $1 /* /* */ */ -- 🦀\n from \"a\"\"b\"",
            "'never closed \\",
            "/* never closed",
            "$a$ never closed",
            "[a]]b] 1.5e3 🦀",
            "",
        ] {
            for dialect in [POSTGRES, MYSQL, Dialect::default()] {
                let text: String = tokens(sql, dialect).map(|token| token.text).collect();
                assert_eq!(text, sql);
            }
        }
    }

    #[test]
    fn finds_the_parameters() {
        for (sql, expected) in [
            ("select :a, (:b), a=:a_1", &["a", "b", "a_1"][..]),
            ("select :a + :a", &["a"]),
            ("select 'x :a', \":a\", E'\\' :a', $$ :a $$", &[]),
            ("select 1 -- :a\n /* :a */", &[]),
            ("select a::int, a :: int, '1'::text, :a::int", &["a"]),
            ("select a[1:n], a[:n], a[b :n], a[(:n)]", &["n"]),
            ("select array[:a, :b], [:c]", &["a", "b", "c"]),
            ("select {'a': b, 'c' :d, 'e': :f}", &["f"]),
            ("select a:b, 12:30, :1, : a, x := y", &[]),
            ("select :é", &["é"]),
        ] {
            assert_eq!(parameter_names(sql, POSTGRES), expected, "{sql}");
        }
        assert_eq!(
            parameter_names("select '\\' :a', `:b`, :c #:d", MYSQL),
            ["c"]
        );
        let brackets = Dialect {
            bracket_quotes: true,
            ..Dialect::default()
        };
        assert_eq!(parameter_names("select [a :b], :c", brackets), ["c"]);
    }

    #[test]
    fn binds_the_values_apart() {
        let text = |text: &str| Some(text.to_owned());
        let values = vec![
            ("a".to_owned(), text("'; drop table t")),
            ("b".to_owned(), None),
        ];
        let sql = "select :b::int, ':a', :a, :b";
        let bound = bind(sql, POSTGRES, &values, false, |n| format!("${n}")).unwrap();
        let expected = "select $1::int, ':a', $2, $1".to_owned();
        assert_eq!(bound, (expected, vec![None, text("'; drop table t")]));
        let (sql, bound) = bind(sql, MYSQL, &values, true, |_| "?".into()).unwrap();
        assert_eq!(sql, "select ?::int, ':a', ?, ?");
        assert_eq!(bound, [None, text("'; drop table t"), None]);
        assert!(bind("select :c", POSTGRES, &values, false, |_| "?".into()).is_err());
    }

    #[test]
    fn finds_the_verb() {
        for (sql, expected) in [
            ("-- a\n select 1", "SELECT"),
            ("with a as (delete from b) insert into c select 1", "INSERT"),
            ("with recursive a (n) as (select 1) select 2", "SELECT"),
            ("explain analyze delete from a", "DELETE"),
            ("explain delete from a", "EXPLAIN"),
            ("(select 1)", ""),
        ] {
            assert_eq!(verb(sql, POSTGRES), expected, "{sql}");
        }
    }

    #[test]
    fn sees_a_forgotten_where() {
        for sql in [
            "update t set a = 1",
            "/* where */ DELETE FROM t -- where",
            "update t set a = (select b from c where d = 1)",
            "update t set a = 'where'",
            "delete from t returning \"where\"",
            "with a as (select 1 where true) update t set b = 1",
            "with a as (delete from t returning *) select * from a where b = 1",
            "with a as (select 1), b as (update t set c = 1) select 1",
            "explain (analyze, verbose) delete from t",
            "delete from t using u",
        ] {
            assert!(unfiltered(sql, POSTGRES).is_some(), "{sql}");
        }
        for sql in [
            "update t set a = 1 where b = 2",
            "delete from t where (a) = 1",
            "delete from t limit 5",
            "delete top (5) from t",
            "delete a from a join b on a.c = b.c",
            "with a as (delete from t where b = 1 returning *) select * from a",
            "insert into t values (1) on conflict do update set a = 1",
            "select * from t for update",
            "explain delete from t",
            "create trigger a after insert on t begin delete from b; end",
            "alter table t update a = 1 where b = 2",
            "truncate t",
            "grant update on t to a",
            "",
            ")) delete from t",
        ] {
            assert_eq!(unfiltered(sql, POSTGRES), None, "{sql}");
        }
    }

    #[test]
    fn tells_a_transaction_from_a_block() {
        let control = |sql| control(sql, Dialect::default());
        for sql in [
            "BEGIN",
            "/* a */ begin;",
            "Begin Tran",
            "BEGIN READ ONLY",
            "START TRANSACTION",
        ] {
            assert_eq!(control(sql), Some(Control::Begin), "{sql}");
        }
        for sql in ["commit", "ROLLBACK TO a", "END", "ABORT"] {
            assert_eq!(control(sql), Some(Control::End), "{sql}");
        }
        for sql in [
            "",
            "BEGIN DELETE t END",
            "START REPLICA",
            "SELECT 1",
            "\"BEGIN\"",
        ] {
            assert_eq!(control(sql), None, "{sql}");
        }
    }
}
