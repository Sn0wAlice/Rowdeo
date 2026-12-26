//! Cuts a script into statements. The body of a trigger has `;` of its own.

use rowdeo_core::{Dialect, split_statements};

const DIALECT: Dialect = Dialect {
    backslash_escapes: false,
    backtick_quotes: true,
    nested_comments: false,
    hash_comments: false,
};

/// Like SQLite's own shell, a trigger goes on up to a statement that is only `END`: the one of a
/// `CASE` always has something before it.
// ponytail: the shared splitter does not know `[quoted names]`, so one with a `;` or a quote in it
// is cut there. It needs an option in rowdeo-core if somebody meets one.
pub fn split(text: &str) -> Vec<&str> {
    let mut statements = vec![];
    let mut pieces = split_statements(text, DIALECT).into_iter();
    while let Some(first) = pieces.next() {
        let mut last = first;
        if creates_trigger(first) {
            for piece in pieces.by_ref() {
                last = piece;
                let mut words = words(piece);
                if is(words.next(), "END") && words.next().is_none() {
                    break;
                }
            }
        }
        // Both are parts of `text`.
        let offset = |part: &str| part.as_ptr() as usize - text.as_ptr() as usize;
        statements.push(&text[offset(first)..offset(last) + last.len()]);
    }
    statements
}

fn creates_trigger(statement: &str) -> bool {
    let mut words = words(statement).skip_while(|word| {
        ["EXPLAIN", "QUERY", "PLAN"]
            .iter()
            .any(|w| is(Some(word), w))
    });
    is(words.next(), "CREATE")
        && match words.next() {
            Some(word) if is(Some(word), "TEMP") || is(Some(word), "TEMPORARY") => {
                is(words.next(), "TRIGGER")
            }
            word => is(word, "TRIGGER"),
        }
}

fn is(word: Option<&str>, keyword: &str) -> bool {
    word.is_some_and(|word| word.eq_ignore_ascii_case(keyword))
}

/// The words of a statement up to its first symbol, without the comments. A symbol is a word too.
fn words(mut text: &str) -> impl Iterator<Item = &str> {
    std::iter::from_fn(move || {
        loop {
            text = text.trim_start();
            if let Some(comment) = text.strip_prefix("--") {
                text = comment.split_once('\n').map_or("", |(_, rest)| rest);
            } else if let Some(comment) = text.strip_prefix("/*") {
                text = comment.split_once("*/").map_or("", |(_, rest)| rest);
            } else {
                break;
            }
        }
        let symbol = |c: char| !c.is_alphanumeric() && c != '_';
        let end = match text.find(symbol) {
            Some(0) => text.chars().next()?.len_utf8(),
            Some(end) => end,
            None => text.len(),
        };
        let (word, rest) = text.split_at(end);
        text = rest;
        (!word.is_empty()).then_some(word)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_triggers_whole() {
        let trigger = "-- ; note
            create /* ; */ temp trigger t after insert on a begin
                update a set x = case when 1 then 'END;' else 2 end;
                -- the end;
                delete from b;
            END";
        let script = format!("select 1; {trigger}; select 2;");
        assert_eq!(split(&script), ["select 1", trigger, "select 2"]);
        let explained = format!(
            "EXPLAIN QUERY PLAN {}",
            trigger.trim_start_matches("-- ; note")
        );
        assert_eq!(split(&explained), [explained.trim()]);
        // Ends like a trigger, without being one.
        let plain = "begin; create table trigger_log (a); insert into t values ('x;y'); end";
        assert_eq!(split(plain).len(), 4);
        // Not finished: SQLite says so, rather than running its pieces.
        assert_eq!(
            split("create trigger t begin delete from a; select 1").len(),
            1
        );
        assert!(split("-- nothing").is_empty());
        assert_eq!(split("select `a;b`; select 'it''s;'").len(), 2);
    }
}
