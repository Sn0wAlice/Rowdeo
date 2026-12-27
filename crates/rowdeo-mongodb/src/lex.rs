//! Cuts what the user writes into tokens, then into statements.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Word,
    Number,
    /// With its quotes.
    Text,
    /// With its slashes and its options.
    Regex,
    Symbol,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Token<'a> {
    pub kind: Kind,
    pub text: &'a str,
    pub at: usize,
}

impl Token<'_> {
    pub fn is(&self, symbol: &str) -> bool {
        self.kind == Kind::Symbol && self.text == symbol
    }
}

/// Without spaces and comments. What is not closed goes on to the end of its line, or of the text
/// for a comment: the parser then says so.
pub fn tokens(text: &str) -> Vec<Token<'_>> {
    let mut tokens = vec![];
    let mut at = 0;
    while let Some(first) = text[at..].chars().next() {
        let rest = &text[at..];
        let length = |stop: fn(char) -> bool| rest.find(stop).unwrap_or(rest.len());
        let (kind, length) = match first {
            _ if first.is_whitespace() || first == '\u{feff}' => (None, first.len_utf8()),
            '/' if rest.starts_with("//") => (None, length(|c| c == '\n')),
            '/' if rest.starts_with("/*") => {
                (None, rest[2..].find("*/").map_or(rest.len(), |end| end + 4))
            }
            '/' => {
                let end = closed(rest, '/');
                let options = rest[end..].find(|c: char| !c.is_ascii_alphabetic());
                (
                    Some(Kind::Regex),
                    options.map_or(rest.len(), |more| end + more),
                )
            }
            '"' | '\'' | '`' => (Some(Kind::Text), closed(rest, first)),
            _ if first.is_ascii_digit() => (Some(Kind::Number), number(rest)),
            '.' if rest[1..].starts_with(|c: char| c.is_ascii_digit()) => {
                (Some(Kind::Number), number(rest))
            }
            _ if is_word(first) => (Some(Kind::Word), length(|c| !is_word(c))),
            _ => (Some(Kind::Symbol), first.len_utf8()),
        };
        if let Some(kind) = kind {
            let text = &rest[..length];
            tokens.push(Token { kind, text, at });
        }
        at += length;
    }
    tokens
}

fn is_word(char: char) -> bool {
    char.is_alphanumeric() || matches!(char, '_' | '$')
}

/// Letters too, so that `12abc` is one mistake and not two tokens.
fn number(rest: &str) -> usize {
    let mut before = ' ';
    let end = rest.find(|c: char| {
        let sign = matches!(c, '+' | '-') && matches!(before, 'e' | 'E');
        before = c;
        !(is_word(c) || c == '.' || sign)
    });
    end.unwrap_or(rest.len())
}

/// Where a text or a regular expression ends.
fn closed(rest: &str, quote: char) -> usize {
    let (mut escaped, mut class) = (false, false);
    for (at, char) in rest.char_indices().skip(1) {
        match char {
            '\n' if quote != '`' => return at,
            _ if escaped => escaped = false,
            '\\' => escaped = true,
            '[' if quote == '/' => class = true,
            ']' => class = false,
            _ if char == quote && !class => return at + quote.len_utf8(),
            _ => {}
        }
    }
    rest.len()
}

/// A statement ends at a `;`, or at the end of a line when the next one does not go on with it.
pub fn split(text: &str) -> Vec<&str> {
    let mut statements = vec![];
    let mut start: Option<usize> = None;
    let mut depth = 0_i32;
    let mut last: Option<Token<'_>> = None;
    for token in tokens(text) {
        if let (Some(from), Some(before)) = (start, last) {
            let end = before.at + before.text.len();
            let goes_on = [".", "(", "["].iter().any(|symbol| token.is(symbol)) || before.is(".");
            let new_line = text[end..token.at].contains('\n');
            // A bracket left open does not swallow what follows.
            let restarts = token.text == "db" && !before.is(":") && !before.is(",");
            if new_line && !goes_on && (depth <= 0 || restarts) {
                statements.push(&text[from..end]);
                (start, depth) = (None, 0);
            }
        }
        if token.is(";") && depth <= 0 {
            if let (Some(from), Some(before)) = (start, last) {
                statements.push(&text[from..before.at + before.text.len()]);
            }
            (start, last, depth) = (None, None, 0);
            continue;
        }
        if token.kind == Kind::Symbol {
            depth += match token.text {
                "(" | "[" | "{" => 1,
                ")" | "]" | "}" => -1,
                _ => 0,
            };
        }
        start.get_or_insert(token.at);
        last = Some(token);
    }
    if let (Some(from), Some(before)) = (start, last) {
        statements.push(&text[from..before.at + before.text.len()]);
    }
    statements
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_as_the_shell_does() {
        let text = "// all; of them\ndb.a.find({ x: ';', y: /[/;]\"/i })\n  .limit(5) // five\n\ndb.b.find(\n  {}\n);;\ndb.c.\n  count() ; db.d.find() /* ; */\n\"db\"\n";
        assert_eq!(
            split(text),
            [
                "db.a.find({ x: ';', y: /[/;]\"/i })\n  .limit(5)",
                "db.b.find(\n  {}\n)",
                "db.c.\n  count()",
                "db.d.find()",
                "\"db\"",
            ]
        );
        assert!(split(" // nothing\n;").is_empty());
        // One mistake does not hide the next statement.
        assert_eq!(split("db.a.find({\ndb.b.find()").len(), 2);
        assert_eq!(split("db.a.find('x)\ndb.b.find()").len(), 2);
        assert_eq!(split("db.a.find({\n  a:\n  db\n})").len(), 1);
    }

    #[test]
    fn reads_every_character_once() {
        for text in [
            "é.b🦀 'a\\'b' `a\nb` 1.5e-3 .5 -7 /a\\/b/gi {$a:1}",
            "/* open",
            "'\\",
        ] {
            let mut end = 0;
            for token in tokens(text) {
                assert!(token.at >= end && !token.text.is_empty());
                end = token.at + token.text.len();
            }
        }
        let kinds: Vec<_> = tokens("a 1.5e-3 .5 -7 'x' /a/i")
            .iter()
            .map(|token| token.text.to_owned())
            .collect();
        assert_eq!(kinds, ["a", "1.5e-3", ".5", "-", "7", "'x'", "/a/i"]);
    }
}
