//! Lays a statement out over lines. Only spaces and line breaks change: every word, text, name and
//! comment stays as it was written, in the same order. What it does not know well enough stays
//! whole, and so does anything that would read otherwise once laid out.

use serde::Serialize;

use crate::{
    Driver, Error, Result,
    lex::{self, Dialect, Kind, Token, tokens},
};

/// What does not fit in it goes over several lines, where there is a place to break.
const WIDTH: usize = 88;

/// The words of a join, before `JOIN` or `APPLY`.
const JOINS: &[&str] = &[
    "NATURAL", "LEFT", "RIGHT", "FULL", "INNER", "CROSS", "OUTER", "ASOF", "SEMI", "ANTI", "ANY",
    "ALL", "GLOBAL", "ARRAY", "PASTE", "HASH", "LOOP", "MERGE",
];
const SET_OPERATIONS: &[&str] = &["UNION", "EXCEPT", "INTERSECT"];
const WRITES: &[&str] = &["INSERT", "UPDATE", "DELETE", "MERGE"];

/// The statement laid out, or as it is when that is safer. `headings`: the server names a column
/// after the very text of its expression, spaces included.
pub fn layout(statement: &str, dialect: Dialect, headings: bool, indent: &str) -> String {
    let laid = Layout::of(statement, dialect, headings, indent).map(Layout::write);
    match laid {
        Some(laid) if reads_the_same(statement, &laid, dialect) => laid,
        _ => statement.to_owned(),
    }
}

/// A part of a script to replace. Places are counted as editors do, in UTF-16 units.
#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct Edit {
    pub start: usize,
    pub end: usize,
    pub text: String,
}

/// Lays out each statement of a script, and touches nothing between them: neither the comments
/// after the last one, nor `GO`, nor `DELIMITER`.
pub fn edits(script: &str, driver: &dyn Driver, indent: &str) -> Result<Vec<Edit>> {
    let (mut result, mut expected) = (String::with_capacity(script.len()), vec![]);
    let (mut edits, mut at, mut units) = (vec![], 0, 0);
    for statement in driver.split(script) {
        let start = statement.as_ptr().addr() - script.as_ptr().addr();
        let text = layout(
            statement,
            driver.dialect(),
            driver.headings_are_text(),
            indent,
        );
        // `GO 3` gives the same statement three times.
        if start < at {
            expected.push(text);
            continue;
        }
        // The first line starts where the others do.
        let before = script[at..start].trim_end_matches([' ', '\t']);
        let before = if text != statement && before.ends_with('\n') {
            before
        } else {
            &script[at..start]
        };
        let end = start + statement.len();
        let from = units + before.encode_utf16().count();
        units = from + script[at + before.len()..end].encode_utf16().count();
        result.push_str(before);
        result.push_str(&text);
        if text != statement {
            edits.push(Edit {
                start: from,
                end: units,
                text: text.clone(),
            });
        }
        expected.push(text);
        at = end;
    }
    result.push_str(&script[at..]);
    // The lines tell where a statement ends, for some databases.
    if driver.split(&result) != expected {
        return Err(Error::Unsupported(
            "Rowdeo left this file as it is: its statements would not end at the same places."
                .into(),
        ));
    }
    Ok(edits)
}

/// Reads both again, without trusting what wrote the second one.
fn reads_the_same(before: &str, after: &str, dialect: Dialect) -> bool {
    /// Tokens that mean something or are comments, with the space before each.
    fn parts(sql: &str, dialect: Dialect) -> Vec<(Token<'_>, &str)> {
        let mut space = "";
        let mut parts = vec![];
        for token in tokens(sql, dialect) {
            if token.kind == Kind::Space {
                space = token.text;
            } else {
                parts.push((token, std::mem::take(&mut space)));
            }
        }
        parts
    }
    let (old, new) = (parts(before, dialect), parts(after, dialect));
    let same_tokens = old.len() == new.len()
        && old
            .iter()
            .zip(&new)
            .all(|((a, _), (b, _))| a.kind == b.kind && a.text == b.text);
    let same_gaps = || {
        (1..old.len()).all(|at| {
            let (left, right) = (old[at - 1].0, old[at].0);
            let touches = |text: &str| right.kind == Kind::Symbol && text.contains(right.text);
            match (old[at].1.is_empty(), new[at].1.is_empty()) {
                (false, true) => left.text == "(" || touches("),;"),
                (true, false) => {
                    let (a, b) = (left.kind == Kind::Symbol, right.kind == Kind::Symbol);
                    match (a, b) {
                        (true, true) => ",()[]".contains(left.text) || "()[]".contains(right.text),
                        (true, false) => ",()[]=<>".contains(left.text),
                        (false, true) => ")]=<>!".contains(right.text),
                        (false, false) => false,
                    }
                }
                _ => left.kind != Kind::Text || right.kind != Kind::Text || old[at].1 == new[at].1,
            }
        })
    };
    same_tokens
        && same_gaps()
        && lex::parameter_names(before, dialect) == lex::parameter_names(after, dialect)
}

/// What is between two parts.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Gap<'a> {
    None,
    Space,
    /// It means something: it stays as it is, and no line breaks there.
    Kept(&'a str),
}

struct Part<'a> {
    token: Token<'a>,
    gap: Gap<'a>,
    /// A line must start here: after a `-- comment`, or for a comment that had its own line.
    starts_line: bool,
    /// There was an empty line before.
    after_blank: bool,
    /// Where what it opens is closed: a bracket, or `END` for a `CASE`.
    close: Option<usize>,
}

/// How a clause goes over several lines.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Clause {
    Plain,
    /// One line for each item, after this many words.
    List(usize),
    /// One line for each `AND` and `OR`.
    Condition,
}

struct Layout<'a> {
    parts: Vec<Part<'a>>,
    indent: &'a str,
    /// The columns of a `CREATE TABLE`: one on each line, even when they are few.
    columns: Option<usize>,
    /// `ARRAY<INT>` is a type: where there is one, `<` and `>` keep their spaces.
    has_types: bool,
    out: String,
    /// Characters since the start of the line.
    column: usize,
}

impl<'a> Layout<'a> {
    fn of(sql: &'a str, dialect: Dialect, headings: bool, indent: &'a str) -> Option<Self> {
        let mut parts: Vec<Part<'a>> = vec![];
        let mut space = "";
        for token in tokens(sql, dialect) {
            if token.kind == Kind::Space {
                space = token.text;
                continue;
            }
            // Out of a text, `\` tells that the server ends the texts elsewhere than Rowdeo.
            if token.text == "\\" || !is_closed(&token) {
                return None;
            }
            let raw = std::mem::take(&mut space);
            let after_line = parts
                .last()
                .is_some_and(|last| is_line_comment(&last.token));
            let own_line = |token: &Token<'_>| token.kind == Kind::Comment && raw.contains('\n');
            let after_own = parts.last().is_some_and(|last| own_line(&last.token));
            parts.push(Part {
                token,
                gap: if raw.is_empty() {
                    Gap::None
                } else {
                    Gap::Kept(raw)
                },
                starts_line: after_line || after_own || own_line(&token),
                after_blank: raw.matches('\n').count() > 1,
                close: None,
            });
        }
        let mut layout = Self {
            parts,
            indent,
            columns: None,
            has_types: false,
            out: String::with_capacity(sql.len()),
            column: 0,
        };
        layout.pair()?;
        if !layout.is_known(dialect) {
            return None;
        }
        layout.has_types = (1..layout.parts.len())
            .any(|at| layout.text(at) == "<" && layout.is(at - 1, &["ARRAY", "MAP", "STRUCT"]));
        layout.space(headings);
        layout.columns = layout.table_columns();
        Some(layout)
    }

    fn write(mut self) -> String {
        self.block(0, self.parts.len(), 0);
        self.out
    }

    // What the parts are.

    fn is(&self, at: usize, words: &[&str]) -> bool {
        let Some(part) = self.parts.get(at).filter(|part| part.token.is(words)) else {
            return false;
        };
        // `t.from`, `@from`, `:from` and `from.a` are names.
        let named = |at: usize| ".@:$#".contains(self.parts[at].token.text);
        let before = part.gap == Gap::None && at > 0 && named(at - 1);
        !before && self.parts.get(at + 1).is_none_or(|p| p.token.text != ".")
    }

    fn text(&self, at: usize) -> &str {
        self.parts.get(at).map_or("", |part| part.token.text)
    }

    /// The first part from `at` on that is not a comment.
    fn code(&self, mut at: usize) -> usize {
        while self.is_comment(at) {
            at += 1;
        }
        at
    }

    fn is_comment(&self, at: usize) -> bool {
        let part = self.parts.get(at);
        part.is_some_and(|part| part.token.kind == Kind::Comment)
    }

    /// The last part before `at` that is not a comment.
    fn code_before(&self, at: usize) -> Option<usize> {
        (0..at).rev().find(|at| !self.is_comment(*at))
    }

    /// The parts of a range that are not inside brackets nor a `CASE`.
    fn top(&self, start: usize, end: usize) -> impl Iterator<Item = usize> {
        let mut at = start;
        std::iter::from_fn(move || {
            let found = (at < end).then_some(at)?;
            at = self.parts[at].close.unwrap_or(at) + 1;
            Some(found)
        })
    }

    /// Finds what closes each bracket and each `CASE`.
    fn pair(&mut self) -> Option<()> {
        let mut open: Vec<usize> = vec![];
        for at in 0..self.parts.len() {
            let is_symbol = self.parts[at].token.kind == Kind::Symbol;
            match self.text(at) {
                "(" | "[" | "{" if is_symbol => open.push(at),
                ")" | "]" | "}" if is_symbol => {
                    // A `CASE` without its `END` is a name.
                    while self.is(*open.last()?, &["CASE"]) {
                        open.pop();
                    }
                    let start = open.pop()?;
                    let pair = [self.text(start), self.text(at)].concat();
                    if !["()", "[]", "{}"].contains(&&*pair) {
                        return None;
                    }
                    self.parts[start].close = Some(at);
                }
                _ if self.is(at, &["CASE"]) => open.push(at),
                _ if self.is(at, &["END"]) => {
                    if let Some(start) = open.pop_if(|start| self.is(*start, &["CASE"])) {
                        self.parts[start].close = Some(at);
                    }
                }
                _ => {}
            }
        }
        open.iter().all(|at| self.is(*at, &["CASE"])).then_some(())
    }

    /// Whether it is a query, a change, a table, a view or an index. The others may hold blocks,
    /// data or commands of a tool, whose lines may matter.
    fn is_known(&self, dialect: Dialect) -> bool {
        let end = self.parts.len();
        let first = self.code(0);
        if self.is(first, &["CREATE"]) {
            const BETWEEN: &[&str] = &[
                "OR",
                "REPLACE",
                "ALTER",
                "TEMP",
                "TEMPORARY",
                "UNLOGGED",
                "UNIQUE",
                "MATERIALIZED",
                "RECURSIVE",
                "CLUSTERED",
                "NONCLUSTERED",
            ];
            let kind = (first + 1..end).find(|at| !self.is(*at, BETWEEN));
            if !kind.is_some_and(|at| self.is(at, &["TABLE", "VIEW", "INDEX"])) {
                return false;
            }
        } else if !(self.is(
            first,
            &["SELECT", "WITH", "VALUES", "REPLACE", "EXPLAIN", "FROM"],
        ) || self.is(first, WRITES)
            || self.is_query(first, end))
        {
            return false;
        }
        // The rows that follow the name of a format are data.
        if self.is(first, &["INSERT"]) && self.top(first, end).any(|at| self.is(at, &["FORMAT"])) {
            return false;
        }
        // T-SQL needs no `;` between statements, and their lines are all that tells them apart.
        const OTHERS: &[&str] = &[
            "DECLARE",
            "WHILE",
            "EXEC",
            "EXECUTE",
            "PRINT",
            "BEGIN",
            "RETURN",
            "GOTO",
            "THROW",
            "RAISERROR",
            "TRUNCATE",
            "DROP",
            "CREATE",
            "ALTER",
            "GRANT",
            "USE",
            "IF",
            "COMMIT",
            "ROLLBACK",
        ];
        let changes = self
            .top(first, end)
            .any(|at| self.is(at, &["UPDATE", "MERGE"]));
        !dialect.bracket_quotes
            || !self.top(first + 1, end).any(|at| {
                self.is(at, OTHERS) && !self.is(at + 1, &["NOT", "EXISTS"])
                    || !changes && self.is(at, &["SET"])
            })
    }

    /// Whether what is between two brackets has clauses.
    fn is_query(&self, start: usize, end: usize) -> bool {
        let first = self.code(start);
        if first >= end {
            return false;
        }
        if let Some(close) = self.parts[first].close.filter(|_| self.text(first) == "(") {
            return self.is_query(first + 1, close);
        }
        self.is(first, &["SELECT", "WITH"]) || self.is(first, WRITES)
    }

    /// Where the columns of a new table start, when there are several.
    fn table_columns(&self) -> Option<usize> {
        let end = self.parts.len();
        let first = self.code(0);
        if !self.is(first, &["CREATE"]) {
            return None;
        }
        let table = self.top(first, end).find(|at| self.is(*at, &["TABLE"]))?;
        let open = self.top(table, end).find(|at| self.text(*at) == "(")?;
        let close = self.parts[open].close?;
        let before = self.top(table, open);
        // `CREATE TABLE a PARTITION OF b FOR VALUES IN (1, 2)`, `CREATE TABLE a AS (SELECT 1)`
        let is_columns = !before
            .into_iter()
            .any(|at| self.is(at, &["AS", "PARTITION"]))
            && !self.is_query(open + 1, close);
        let several = self.top(open + 1, close).any(|at| self.text(at) == ",");
        (is_columns && several).then_some(open)
    }

    // The spaces.

    fn space(&mut self, headings: bool) {
        let mut kept = vec![false; self.parts.len()];
        // PostgreSQL joins two texts that a line break separates, and no others.
        let (mut text, mut since) = (false, 0);
        for at in 0..self.parts.len() {
            if self.is_comment(at) {
                continue;
            }
            let is_text = self.parts[at].token.kind == Kind::Text;
            if text && is_text {
                kept[since + 1..=at].fill(true);
            }
            (text, since) = (is_text, at);
        }
        if headings {
            for at in 0..self.parts.len() {
                if self.is(at, &["SELECT", "RETURNING"]) {
                    self.keep_headings(at, &mut kept);
                }
            }
        }
        for at in 0..self.parts.len() {
            if let Some(close) = self.parts[at].close.filter(|_| self.text(at) == "{") {
                kept[at + 1..=close].fill(true);
            }
        }
        let gaps: Vec<_> = (0..self.parts.len())
            .map(|at| {
                let raw = self.parts[at].gap;
                match raw {
                    _ if kept[at] => raw,
                    _ if at == 0 => Gap::None,
                    _ => self.gap(at),
                }
            })
            .collect();
        for (part, gap) in self.parts.iter_mut().zip(gaps) {
            part.gap = gap;
        }
    }

    fn gap(&self, at: usize) -> Gap<'a> {
        let (left, right) = (&self.parts[at - 1], &self.parts[at]);
        let is_symbol = |part: &Part<'_>, text: &str| {
            part.token.kind == Kind::Symbol && text.contains(part.token.text)
        };
        let comments = self.is_comment(at - 1) || self.is_comment(at);
        if !comments && (is_symbol(left, "(") || is_symbol(right, "),;")) {
            return Gap::None;
        }
        if right.gap != Gap::None
            || is_symbol(left, ",")
            || self.comparison(at).is_some_and(|(start, _)| start == at)
            || self.comparison(at - 1).is_some_and(|(_, end)| end == at)
        {
            return Gap::Space;
        }
        Gap::None
    }

    /// Where the sign that compares and holds a part starts and ends. Nothing else may
    /// touch it: with another sign, it may be another operator.
    fn comparison(&self, at: usize) -> Option<(usize, usize)> {
        let sign = |at: usize| {
            let part = &self.parts[at];
            part.token.kind == Kind::Symbol && !"()[]{},;.".contains(part.token.text)
        };
        if !sign(at) {
            return None;
        }
        let glued = |at: usize| self.parts[at].gap == Gap::None;
        let mut start = at;
        while start > 0 && glued(start) && sign(start - 1) {
            start -= 1;
        }
        let mut end = at + 1;
        while end < self.parts.len() && glued(end) && sign(end) {
            end += 1;
        }
        let sign: String = (start..end).map(|at| self.text(at)).collect();
        let compares = match &*sign {
            "=" | "<>" | "!=" | "<=" | ">=" => true,
            "<" | ">" => !self.has_types,
            _ => false,
        };
        compares.then_some((start, end))
    }

    /// Keeps the text of the columns that a `SELECT` gives no name to.
    fn keep_headings(&self, select: usize, kept: &mut [bool]) {
        let mut start = select + 1;
        while self.is_comment(start) || self.is(start, &["DISTINCT", "ALL"]) {
            start += 1;
        }
        let ends = |at: usize| {
            self.is(at, &["FROM", "INTO", "WHERE", "ORDER", "LIMIT"])
                || self.is(at, SET_OPERATIONS)
                || ")];".contains(self.text(at))
        };
        let end = self.top(start, self.parts.len()).find(|at| ends(*at));
        let end = end.unwrap_or(self.parts.len());
        for (first, last) in self.items(start, end) {
            let first = self.code(first);
            let last = if self.text(last - 1) == "," {
                last - 1
            } else {
                last
            };
            let Some(last) = self.code_before(last).filter(|last| *last > first) else {
                continue;
            };
            let has_name = self.top(first, last).any(|at| self.is(at, &["AS"]));
            let is_column = !self.is(first, &["NOT", "CASE", "EXISTS", "BINARY", "INTERVAL"])
                && (first..=last).all(|at| {
                    matches!(self.parts[at].token.kind, Kind::Word | Kind::Name)
                        || self.text(at) == "."
                })
                && last - first <= 2;
            if !has_name && !is_column {
                kept[first + 1..=last].fill(true);
            }
        }
    }

    /// The items of a list, each with the comma that ends it and the comment on the same line.
    fn items(&self, start: usize, end: usize) -> Vec<(usize, usize)> {
        let mut items = vec![];
        let mut first = start;
        for at in self.top(start, end) {
            if self.text(at) == "," && self.parts[at].token.kind == Kind::Symbol {
                let mut next = at + 1;
                while next < end && self.is_comment(next) && !self.parts[next].starts_line {
                    next += 1;
                }
                items.push((first, next));
                first = next;
            }
        }
        if first < end {
            items.push((first, end));
        }
        items
    }

    // The clauses.

    /// Where each clause of a range starts.
    fn clauses(&self, start: usize, end: usize) -> Vec<(usize, Clause)> {
        let mut clauses = vec![];
        let first = self.code(start);
        let is_create = self.is(first, &["CREATE"]);
        let mut verb = first;
        // Before the query of `CREATE VIEW` or `EXPLAIN`, these words mean something else.
        let mut active = !is_create && !self.is(first, &["EXPLAIN"]);
        let mut until = first;
        let mut last = first;
        for at in self.top(first, end) {
            if at < until {
                continue;
            }
            let starts_query = self.is(at, &["SELECT"])
                || self.is(at, &["WITH"]) && self.text(at + 1) != "("
                || !is_create && self.is(at, WRITES);
            if !active && starts_query && at > first {
                active = true;
                verb = at;
            }
            let found = if active {
                self.clause(at, verb, last)
            } else {
                self.table_option(at).filter(|_| is_create)
            };
            let Some((clause, length)) = found.or((at == first).then_some((Clause::Plain, 1)))
            else {
                continue;
            };
            if self.is(at, WRITES) {
                verb = at;
            }
            until = at + length;
            last = at;
            // The comments just above a clause go with it.
            let mut from = at;
            while from > start && self.is_comment(from - 1) && self.parts[from - 1].starts_line {
                from -= 1;
            }
            let from = if clauses.is_empty() { start } else { from };
            if from == start || !matches!(self.parts[from].gap, Gap::Kept(_)) {
                clauses.push((from, clause));
            }
        }
        clauses
    }

    /// The clause that starts there, and how many parts say so. `verb` is what the statement does,
    /// `last` where the clause before starts.
    fn clause(&self, at: usize, verb: usize, last: usize) -> Option<(Clause, usize)> {
        use Clause::{Condition, List, Plain};
        let before = self.code_before(at);
        let after = |words: &[&str]| before.is_some_and(|at| self.is(at, words));
        let next = |words: &[&str]| self.is(at + 1, words);
        let part = self.parts.get(at)?;
        if part.token.kind != Kind::Word {
            return None;
        }
        if self.is(at, JOINS) || self.is(at, &["JOIN", "STRAIGHT_JOIN"]) {
            let mut end = at;
            while self.is(end, JOINS) {
                end += 1;
            }
            if self.is(end, &["JOIN", "APPLY", "STRAIGHT_JOIN"]) {
                return Some((Condition, end + 1 - at));
            }
        }
        if self.is(at, &["SELECT"]) {
            let distinct = usize::from(next(&["DISTINCT", "ALL"]));
            return Some((List(1 + distinct), 1));
        }
        if self.is(at, &["FROM"]) && !after(&["DELETE", "DISTINCT"]) {
            return Some((List(1), 1));
        }
        if self.is(at, &["WHERE", "HAVING", "PREWHERE", "QUALIFY"]) {
            return Some((Condition, 1));
        }
        if self.is(at, &["GROUP", "ORDER"]) && next(&["BY"]) {
            return Some((List(2), 2));
        }
        if self.is(at, &["OFFSET"]) && self.is(last, &["LIMIT"]) {
            return None;
        }
        if self.is(
            at,
            &["LIMIT", "OFFSET", "FETCH", "WINDOW", "SETTINGS", "FORMAT"],
        ) || self.is(at, &["ON"]) && next(&["CONFLICT", "DUPLICATE"])
            || self.is(at, &["FOR"]) && next(&["UPDATE", "SHARE", "NO", "KEY", "XML", "JSON"])
        {
            // `format(a)` and `a AS format` are not clauses.
            let is_name = self.text(at + 1) == "(" || after(&["AS"]);
            return (!is_name).then_some((Plain, 1));
        }
        if self.is(at, SET_OPERATIONS) {
            // `SELECT * EXCEPT (a)`
            let columns = before.is_some_and(|at| self.text(at) == "*");
            return (!columns || next(&["ALL", "DISTINCT", "SELECT"])).then_some((Plain, 1));
        }
        let merges = self.is(verb, &["MERGE"]);
        if self.is(at, &["SET"]) && self.is(verb, &["UPDATE"]) {
            return Some((List(1), 1));
        }
        if self.is(at, &["VALUES"]) && !merges && !after(&["DEFAULT"]) {
            return Some((List(1), 1));
        }
        if self.is(at, &["RETURNING", "OUTPUT"]) {
            return Some((List(1), 1));
        }
        if merges && self.is(at, &["USING", "WHEN"]) {
            return Some((Plain, 1));
        }
        let other = &["FOR", "ON", "DO", "THEN", "KEY", "OF", "OR"];
        if self.is(at, WRITES) && !after(other) && self.text(at + 1) != "(" {
            return Some((Plain, 1));
        }
        None
    }

    /// What follows the columns of a new table.
    fn table_option(&self, at: usize) -> Option<(Clause, usize)> {
        let by = self.is(at, &["ORDER", "PARTITION", "SAMPLE"]) && self.is(at + 1, &["BY"]);
        let key = self.is(at, &["PRIMARY"]) && self.is(at + 1, &["KEY"]);
        let is_option = by || key || self.is(at, &["ENGINE", "SETTINGS", "TTL"]);
        let has_columns = self.columns.is_some_and(|open| at > open);
        (is_option && has_columns).then_some((Clause::Plain, 1))
    }

    // The lines.

    fn new_line(&mut self, depth: usize) {
        self.out.truncate(self.out.trim_end_matches(' ').len());
        self.out.push('\n');
        for _ in 0..depth {
            self.out.push_str(self.indent);
        }
        self.column = depth * self.indent.chars().count();
    }

    fn put(&mut self, text: &str) {
        self.out.push_str(text);
        self.column = match text.rsplit_once('\n') {
            Some((_, line)) => line.chars().count(),
            None => self.column + text.chars().count(),
        };
    }

    /// Writes a part at the end of the line, or on another one when it has to.
    fn part(&mut self, at: usize, depth: usize) {
        let Part {
            token,
            gap,
            starts_line,
            after_blank,
            ..
        } = self.parts[at];
        match gap {
            Gap::Kept(raw) => self.put(raw),
            _ if starts_line && at > 0 => {
                if after_blank && token.kind == Kind::Comment {
                    self.out.push('\n');
                }
                self.new_line(depth);
            }
            Gap::Space => self.put(" "),
            Gap::None => {}
        }
        self.put(token.text);
    }

    /// Writes a part on another line, unless its space has to stay.
    fn part_below(&mut self, at: usize, depth: usize) {
        if matches!(self.parts[at].gap, Gap::Kept(_)) {
            return self.part(at, depth);
        }
        self.new_line(depth);
        self.put(self.parts[at].token.text);
    }

    /// Whether a range can stay on the line. Its first part is written without what is before it.
    fn fits(&self, start: usize, end: usize) -> bool {
        if self
            .columns
            .is_some_and(|open| (start..end).contains(&open))
        {
            return false;
        }
        let mut width = self.column + 1;
        for (index, part) in self.parts[start..end].iter().enumerate() {
            let breaks = index > 0 && part.starts_line;
            let gap = match part.gap {
                Gap::Kept(raw) if index > 0 => raw,
                Gap::Space if index > 0 => " ",
                _ => "",
            };
            if breaks || gap.contains('\n') || part.token.text.contains('\n') {
                return false;
            }
            width += gap.chars().count() + part.token.text.chars().count();
        }
        width <= WIDTH + 1
    }

    /// Writes the clauses of a query, from the place where the line is.
    fn block(&mut self, start: usize, end: usize, depth: usize) {
        let clauses = self.clauses(start, end);
        for (index, (from, clause)) in clauses.iter().enumerate() {
            let to = clauses.get(index + 1).map_or(end, |(next, _)| *next);
            if index > 0 {
                if self.parts[*from].after_blank {
                    self.out.push('\n');
                }
                self.new_line(depth);
            }
            self.write_clause(*from, to, *clause, depth);
        }
    }

    /// The line is ready for its first part.
    fn write_clause(&mut self, start: usize, end: usize, clause: Clause, depth: usize) {
        let first = self.code(start).min(end);
        for at in start..end {
            if at > start && (at <= first) && self.parts[at].starts_line {
                self.new_line(depth);
            } else if at > start && at <= first {
                self.put(" ");
            }
            if at < first {
                self.put(self.parts[at].token.text);
            } else {
                break;
            }
        }
        if first >= end {
            return;
        }
        if self.fits(first, end) {
            self.put(self.parts[first].token.text);
            for at in first + 1..end {
                self.part(at, depth + 1);
            }
            return;
        }
        match clause {
            Clause::List(words) => {
                let list = first + words;
                let items = self.items(list, end);
                if items.len() > 1 {
                    self.put(self.parts[first].token.text);
                    for at in first + 1..list {
                        self.part(at, depth + 1);
                    }
                    for (from, to) in items {
                        self.line(from, to, depth + 1);
                    }
                } else {
                    self.inline(first, end, depth, false, true);
                }
            }
            Clause::Condition => self.inline(first, end, depth, true, true),
            Clause::Plain => self.inline(first, end, depth, false, true),
        }
    }

    /// Writes an item on a line of its own.
    fn line(&mut self, start: usize, end: usize, depth: usize) {
        if matches!(self.parts[start].gap, Gap::Kept(_)) {
            return self.inline(start, end, depth, false, false);
        }
        self.new_line(depth);
        self.inline(start, end, depth, false, true);
    }

    /// Writes a range one part after the other. Only what is in brackets and does not fit goes over
    /// several lines, and the parts of a condition. `ready`: the line is ready for the first part.
    fn inline(&mut self, start: usize, end: usize, depth: usize, condition: bool, ready: bool) {
        let mut at = start;
        let mut between = false;
        while at < end {
            let is_and = self.is(at, &["AND"]) && !std::mem::take(&mut between);
            between |= self.is(at, &["BETWEEN"]);
            if at == start && ready {
                self.put(self.parts[at].token.text);
            } else if condition && at > start && (is_and || self.is(at, &["OR"])) {
                self.part_below(at, depth + 1);
            } else {
                self.part(at, depth + 1);
            }
            let Some(close) = self.parts[at].close.filter(|close| *close < end) else {
                at += 1;
                continue;
            };
            self.group(at, close, depth + usize::from(condition && at > start));
            at = close + 1;
        }
    }

    /// Writes what `open` opens, once it is written itself.
    fn group(&mut self, open: usize, close: usize, depth: usize) {
        let inner = open + 1;
        let fits = self.fits(open, close + 1) && self.columns != Some(open);
        if self.is(open, &["CASE"]) {
            let mut at = inner;
            while at <= close {
                let part_end = self.parts[at].close.unwrap_or(at);
                if !fits && self.is(at, &["WHEN", "ELSE"]) {
                    self.part_below(at, depth + 1);
                } else if !fits && at == close {
                    self.part_below(at, depth);
                } else {
                    self.part(at, depth + 1);
                }
                if part_end > at && at < close {
                    self.group(at, part_end, depth + 1);
                }
                at = part_end + 1;
            }
            return;
        }
        let kept = |at: usize| matches!(self.parts[at].gap, Gap::Kept(_));
        let is_query = self.text(open) == "(" && self.is_query(inner, close);
        let items = self.items(inner, close);
        let has_condition = self.top(inner, close).any(|at| self.is(at, &["AND", "OR"]));
        let can_break = !kept(inner)
            && !kept(close)
            && self.text(open) != "{"
            && (is_query || items.len() > 1 || has_condition);
        if fits || inner == close || !can_break {
            self.inline(inner, close, depth, false, false);
            return self.part(close, depth);
        }
        if is_query {
            self.new_line(depth + 1);
            self.block(inner, close, depth + 1);
        } else if items.len() > 1 {
            for (from, to) in items {
                self.line(from, to, depth + 1);
            }
        } else {
            self.new_line(depth + 1);
            self.inline(inner, close, depth, true, true);
        }
        self.part_below(close, depth);
    }
}

fn is_line_comment(token: &Token<'_>) -> bool {
    token.kind == Kind::Comment && !token.text.starts_with("/*")
}

/// Whether a text, a name or a comment has its end.
pub(crate) fn is_closed(token: &Token<'_>) -> bool {
    let text = token.text;
    match token.kind {
        Kind::Comment => !text.starts_with("/*") || text.len() > 3 && text.ends_with("*/"),
        Kind::Text | Kind::Name => {
            let start = text.trim_start_matches(['e', 'E']);
            let end = match start.as_bytes().first() {
                Some(b'[') => "]",
                Some(b'$') => "$",
                _ => &start[..1],
            };
            // An even number of quotes at the end may be doubled ones: the lexer went to the end
            // of the text, and there is nothing after it to lay out wrong.
            start.len() > 1 && start.ends_with(end)
        }
        _ => true,
    }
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
    const SQL_SERVER: Dialect = Dialect {
        backslash_escapes: false,
        backtick_quotes: false,
        bracket_quotes: true,
        dollar_quotes: false,
        nested_comments: true,
        hash_comments: false,
        spaced_dashes: false,
    };

    fn postgres(sql: &str) -> String {
        layout(sql, POSTGRES, false, "  ")
    }

    #[test]
    fn puts_each_clause_on_its_line() {
        for (sql, expected) in [
            (
                "select a,b , c from t left join u on u.id=t.id where a>=1 and b between 1 and 2 order by a limit 10 offset 5",
                "select a, b, c\nfrom t\nleft join u on u.id = t.id\nwhere a >= 1 and b between 1 and 2\norder by a\nlimit 10 offset 5",
            ),
            (
                "SELECT count( * ) FROM (SELECT 1 UNION ALL SELECT 2)x",
                "SELECT count(*)\nFROM (SELECT 1 UNION ALL SELECT 2)x",
            ),
            (
                "insert into t(a,b) values(1,2),(3,4) on conflict do update set a=1",
                "insert into t(a, b)\nvalues(1, 2), (3, 4)\non conflict do update set a = 1",
            ),
            (
                "update t set a=1,b=2 where c is distinct from d",
                "update t\nset a = 1, b = 2\nwhere c is distinct from d",
            ),
            (
                "create table t (a int primary key,b numeric( 10,2 ) not null)",
                "create table t (\n  a int primary key,\n  b numeric(10, 2) not null\n)",
            ),
            (
                "create view v as select a from t",
                "create view v as\nselect a\nfrom t",
            ),
            (
                "delete   from t\n\n where a=1",
                "delete from t\n\nwhere a = 1",
            ),
        ] {
            assert_eq!(postgres(sql), expected, "{sql}");
        }
    }

    #[test]
    fn breaks_what_is_too_long() {
        let sql = "with recent as (select id, customer_id, total from orders where placed_at > now() - interval '30 days' and total > 0)
            select customers.name, case when sum(recent.total) > 1000 then 'large' when sum(recent.total) > 100 then 'medium' else 'small' end as size, count(*) from recent join customers on customers.id = recent.customer_id where customers.country in (select code from countries where is_open) and (customers.is_active or customers.last_seen_at > now() - interval '1 year' or customers.is_partner) group by 1";
        let expected = "\
with recent as (
  select id, customer_id, total
  from orders
  where placed_at > now() - interval '30 days' and total > 0
)
select
  customers.name,
  case
    when sum(recent.total) > 1000 then 'large'
    when sum(recent.total) > 100 then 'medium'
    else 'small'
  end as size,
  count(*)
from recent
join customers on customers.id = recent.customer_id
where customers.country in (select code from countries where is_open)
  and (
    customers.is_active
    or customers.last_seen_at > now() - interval '1 year'
    or customers.is_partner
  )
group by 1";
        assert_eq!(postgres(sql), expected);
    }

    #[test]
    fn leaves_the_comments_where_they_are() {
        let sql = "-- all\nselect a, -- the first\n b /* the second */ from t\n-- only\n-- some\nwhere a = 1 -- end";
        let expected = "-- all\nselect\n  a, -- the first\n  b /* the second */\nfrom t\n-- only\n-- some\nwhere a = 1 -- end";
        assert_eq!(postgres(sql), expected);
        assert_eq!(
            postgres("select /*+ hint */ 1 from t"),
            "select /*+ hint */ 1\nfrom t"
        );
    }

    /// What looks the same to a reader, and not to a server.
    #[test]
    fn changes_nothing_that_matters() {
        for sql in [
            // Two texts are one when a line break separates them.
            "select 'a'\n   'b',  1",
            "select 'a' -- c\n 'b'",
            // Signs that make another operator, or a comment.
            "select a - -1, a<-1, a=-1, a = - 1, a->>'b', a::int, a@>b, 1- -1, a / *b",
            "select :a, : a, a[1:2], a [1 :n], @a, @ a",
            "select f(x), f (x), count (*), n'a', x'ff', u&'a'",
            "select 'a  b', \"a  b\", $$ a  b $$, E'\\'  b' /* a  b */",
            "select a.from, \"from\".b from a.where where from.c = 1",
            "select 1.5e3, .5, 1 .5, 1. from t",
            "select case, end from t",
            "select a from t where (a) = (b) and((c))or d",
        ] {
            for headings in [false, true] {
                for dialect in [POSTGRES, MYSQL, SQL_SERVER] {
                    let once = Layout::of(sql, dialect, headings, "  ").map(Layout::write);
                    let Some(once) = once else { continue };
                    assert!(reads_the_same(sql, &once, dialect), "{sql}\n{once}");
                    let twice = layout(&once, dialect, headings, "  ");
                    assert_eq!(twice, once, "{sql}");
                }
            }
        }
        assert_eq!(
            postgres("select 'a'\n   'b',  1"),
            "select\n  'a'\n   'b',\n  1"
        );
        assert_eq!(postgres("select a=-1,a< -1"), "select a=-1, a < -1");
        assert_eq!(postgres("select a>1"), "select a > 1");
        assert_eq!(
            postgres("select cast(a as array<int>), b>1"),
            "select cast(a as array<int>), b>1"
        );
        assert_eq!(postgres("select f (x),f( x )"), "select f (x), f(x)");
    }

    /// Reading all the script again for each sign would take minutes.
    #[test]
    fn lays_out_a_long_script_at_once() {
        let rows = vec!["(1>2,{a:1})"; 20_000].join(",");
        let start = std::time::Instant::now();
        postgres(&format!("insert into t(a,b) values {rows}"));
        assert!(start.elapsed().as_secs() < 5, "{:?}", start.elapsed());
    }

    #[test]
    fn sees_what_reads_otherwise() {
        for (before, after) in [
            ("select a < = b", "select a <= b"),
            ("select a - - 1", "select a -- 1"),
            ("select : a", "select :a"),
            ("select count(a)", "select count (a)"),
            ("select 'a'\n'b'", "select 'a' 'b'"),
            ("select 'a  b'", "select 'a b'"),
            ("select a b", "select b a"),
            ("select N'a'", "select N 'a'"),
            ("select a", "select A"),
            ("select 1 -- a\n + 1", "select 1 -- a + 1"),
        ] {
            assert!(!reads_the_same(before, after, POSTGRES), "{after}");
        }
    }

    #[test]
    fn leaves_whole_what_it_does_not_know() {
        for sql in [
            "do   $$ begin end $$",
            "create function f()   returns int language sql as 'select   1'",
            "create trigger a after insert on t   begin delete from b; end",
            "create virtual table a using fts5(b,   tokenize = 'x')",
            "copy t   from stdin",
            "insert into t   format CSV\n1,  2",
            "select (a   from t",
            "select 'a   from t",
            "\\d   t",
            "grant select   on t to u",
        ] {
            assert_eq!(postgres(sql), sql);
        }
        // Were `\` an ordinary character on this server, `, b, ` would be inside a text.
        let sql = "select 'a\\'   , b, 'c\\'";
        assert_eq!(layout(sql, MYSQL, false, "  "), sql);
        for sql in [
            "select 1\n\ndeclare @a int",
            "select   1\nset nocount on",
            "select   1\nif 1 = 1 select 2",
        ] {
            assert_eq!(layout(sql, SQL_SERVER, false, "  "), sql);
        }
        assert_eq!(
            layout("select 1\nselect 2 from [a  b]", SQL_SERVER, false, "  "),
            "select 1\nselect 2\nfrom [a  b]"
        );
    }

    /// MySQL and SQLite call this column `a+  1`: a query around it may use that name.
    #[test]
    fn keeps_the_names_of_the_columns() {
        let format = |sql| layout(sql, MYSQL, true, "  ");
        assert_eq!(
            format("select a+  1,b  c,count( * ), d+  1  as e,(select  2)  from t"),
            "select a+  1, b c, count( * ), d+ 1 as e, (select  2)\nfrom t"
        );
        assert_eq!(
            layout("select a+  1  from t", MYSQL, false, "  "),
            "select a+ 1\nfrom t"
        );
    }
}
