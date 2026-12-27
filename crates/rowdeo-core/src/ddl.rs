//! Reads the `CREATE TABLE` that a database keeps of its own tables: columns, keys and checks. What
//! it does not know stays as text, so that the driver can write it back, or refuse to touch it.
//! Never for a statement of the user.

use crate::{
    Dialect, Error, Result,
    design::{Design, Field, Part, PartKind, Sorted},
    lex::{Kind, Token, tokens},
};

/// The table that `statements` make: `CREATE TABLE`, then its indexes. What else they make is left
/// out. The keys and checks that stand next to a column come as those of the table, in the order
/// of the text, unless `inline` keeps them with it. The tables of the foreign keys are named as in
/// the text.
pub fn design(statements: &[&str], dialect: Dialect, inline: bool) -> Result<Design> {
    let unknown = || {
        Error::Unsupported(
            "Rowdeo cannot read how this table was made, so it cannot change it.".into(),
        )
    };
    let (table, others) = statements.split_first().ok_or_else(unknown)?;
    let words = tokens(table, dialect).filter(Token::is_code);
    let words: Vec<_> = words.take_while(|token| !token.is(&["TABLE"])).collect();
    // Neither a view, a virtual table nor a foreign one.
    if !matches!(&*words, [create] if create.is(&["CREATE"]))
        && !matches!(&*words, [_, kind] if kind.is(&["UNLOGGED"]))
    {
        return Err(Error::Unsupported(
            "Rowdeo only changes ordinary tables.".into(),
        ));
    }
    let mut design = Design::default();
    for text in cut(table, dialect).ok_or_else(unknown)?.items {
        match item(text, dialect) {
            None => {}
            Some(Item::Table(Clause::Part(part, _))) => design.parts.push(part),
            Some(Item::Table(_)) => return Err(unknown()),
            Some(Item::Column(mut column)) => {
                for clause in &mut column.clauses {
                    let Clause::Part(part, text) = clause else {
                        continue;
                    };
                    if inline {
                        *clause = Clause::Other(std::mem::take(text));
                    } else {
                        design.parts.push(beside(part, &column.name));
                    }
                }
                design.columns.push(column.field());
            }
        }
    }
    let indexes = others.iter().filter_map(|sql| index(sql, dialect));
    design.parts.extend(indexes);
    Ok(design)
}

/// A key or a check next to a column, as one of the table.
pub fn beside(part: &Part, column: &str) -> Part {
    let mut part = part.clone();
    if part.kind != PartKind::Check {
        part.columns = vec![Sorted {
            name: column.to_owned(),
            descending: false,
        }];
    }
    part
}

/// A statement cut around what is between its parentheses.
pub struct Made<'a> {
    /// Up to the parenthesis, included.
    pub head: &'a str,
    pub items: Vec<&'a str>,
    /// From the closing parenthesis.
    pub tail: &'a str,
}

/// One clause of a column, or of the table.
#[expect(clippy::large_enum_variant, reason = "a table has few of them")]
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Clause {
    /// With its text, name included.
    Part(Part, String),
    /// With its text: `ON CONFLICT` may follow.
    NotNull(String),
    Null,
    Default(String),
    /// `AUTO_INCREMENT`
    Automatic,
    /// `GENERATED ALWAYS AS (…)`
    Computed(String),
    Other(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Column {
    pub name: String,
    pub type_name: String,
    pub clauses: Vec<Clause>,
}

impl Column {
    /// Without its keys and checks.
    pub fn field(&self) -> Field {
        let mut field = Field {
            name: self.name.clone(),
            type_name: self.type_name.clone(),
            nullable: true,
            ..Field::default()
        };
        let mut others = vec![];
        for clause in &self.clauses {
            match clause {
                Clause::NotNull(_) => field.nullable = false,
                // The same as none.
                Clause::Default(value) if value.eq_ignore_ascii_case("NULL") => {}
                Clause::Default(value) => field.default = Some(value.clone()),
                Clause::Automatic => field.automatic = true,
                Clause::Computed(text) => field.computed = Some(text.clone()),
                Clause::Other(text) => others.push(&**text),
                Clause::Null | Clause::Part(..) => {}
            }
        }
        field.other = (!others.is_empty()).then(|| others.join(" "));
        field
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Item {
    Column(Column),
    Table(Clause),
}

/// `None` when it has no parentheses, or does not close them.
pub fn cut(sql: &str, dialect: Dialect) -> Option<Made<'_>> {
    let (mut depth, mut start, mut from) = (0, 0, 0);
    let mut items = vec![];
    for token in tokens(sql, dialect) {
        match (token.kind, token.text) {
            (Kind::Symbol, "(") => {
                depth += 1;
                if depth == 1 {
                    (start, from) = (token.end(), token.end());
                }
            }
            (Kind::Symbol, ")") => {
                depth -= 1;
                if depth == 0 {
                    items.push(sql[from..token.at].trim());
                    return Some(Made {
                        head: &sql[..start],
                        items,
                        tail: &sql[token.at..],
                    });
                }
            }
            (Kind::Symbol, ",") if depth == 1 => {
                items.push(sql[from..token.at].trim());
                from = token.end();
            }
            _ => {}
        }
    }
    None
}

/// A name without its quotes.
pub fn plain(token: &str) -> String {
    let Some(quote) = token.chars().next().filter(|c| "\"`['".contains(*c)) else {
        return token.to_owned();
    };
    let end = if quote == '[' { ']' } else { quote };
    let inside = &token[1..token.len().max(2) - 1];
    inside.replace(&format!("{end}{end}"), &end.to_string())
}

/// `None` when there is nothing in it.
pub fn item(text: &str, dialect: Dialect) -> Option<Item> {
    let tokens = tokens(text, dialect);
    // MySQL hides what older servers do not know in `/*!80016 … */`.
    let tokens = tokens.filter(|token| token.is_code() || token.text.starts_with("/*!"));
    let mut reader = Reader {
        text,
        tokens: tokens.collect(),
        at: 0,
    };
    let first = *reader.tokens.first()?;
    let second = reader.tokens.get(1).copied();
    let is_quoted = second.is_some_and(|token| token.kind == Kind::Name);
    let is_table = first.is(&["CONSTRAINT", "PRIMARY", "UNIQUE", "CHECK", "FOREIGN"])
        || first.is(&["KEY", "INDEX"]) && is_quoted
        || first.is(&["FULLTEXT", "SPATIAL"]) && second.is_some_and(|t| t.is(&["KEY", "INDEX"]))
        || first.is(&["PERIOD"]) && second.is_some_and(|token| token.is(&["FOR"]));
    if is_table {
        let clause = reader.clause(true);
        return Some(Item::Table(match clause {
            Clause::Part(mut part, _) => {
                if reader.at < reader.tokens.len() {
                    part.fixed = Some(text.to_owned());
                }
                Clause::Part(part, text.to_owned())
            }
            _ => Clause::Other(text.to_owned()),
        }));
    }
    reader.at = 1;
    let start = reader.at;
    while reader.peek().is_some() && !reader.begins_clause() {
        reader.group();
    }
    let type_name = reader.since(start).to_owned();
    let mut clauses = vec![];
    while reader.peek().is_some() {
        clauses.push(reader.clause(false));
    }
    Some(Item::Column(Column {
        name: plain(first.text),
        type_name,
        clauses,
    }))
}

/// Reads `CREATE INDEX`. `None` when it is another statement.
fn index(sql: &str, dialect: Dialect) -> Option<Part> {
    let code: Vec<_> = tokens(sql, dialect).filter(Token::is_code).collect();
    let at = code.iter().position(|token| token.is(&["INDEX"]))?;
    let (before, after) = code.split_at(at);
    let is_create = before.first()?.is(&["CREATE"]);
    if !is_create || before.iter().any(|token| token.kind != Kind::Word) {
        return None;
    }
    let mut part = Part::new(PartKind::Index);
    part.unique = before.iter().any(|token| token.is(&["UNIQUE"]));
    let mut is_more = before[1..]
        .iter()
        .any(|token| !token.is(&["UNIQUE", "NONCLUSTERED"]));
    let on = after.iter().position(|token| token.is(&["ON"]))?;
    let name = after[1..on].last()?;
    // `CREATE INDEX schema.name ON …`
    part.name = plain(name.text);
    is_more |= after.get(on + 1)?.is(&["ONLY"]);
    if let Some(method) = after[on..].iter().position(|token| token.is(&["USING"])) {
        part.method = after.get(on + method + 1)?.text.to_owned();
    }
    let made = cut(sql, dialect)?;
    let list = &sql[made.head.len()..sql.len() - made.tail.len()];
    match sorted(list, dialect) {
        Some(columns) => part.columns = columns,
        None => is_more = true,
    }
    let left = tokens(&made.tail[1..], dialect).filter(Token::is_code);
    is_more |= left.into_iter().any(|token| token.text != ";");
    part.fixed = is_more.then(|| sql.trim().trim_end_matches(';').to_owned());
    Some(part)
}

/// The columns of a key or an index, from the text between its parentheses. `None` when one of them
/// is more than a name and an order.
pub fn sorted(list: &str, dialect: Dialect) -> Option<Vec<Sorted>> {
    let enclosed = format!("({list})");
    let columns = cut(&enclosed, dialect)?.items.into_iter().map(|column| {
        let code: Vec<_> = tokens(column, dialect)
            .filter(|token| token.kind != Kind::Space)
            .collect();
        let (name, order) = code.split_first()?;
        if !matches!(name.kind, Kind::Word | Kind::Name) {
            return None;
        }
        let descending = match order {
            [] => false,
            [order] if order.is(&["ASC"]) => false,
            [order] if order.is(&["DESC"]) => true,
            _ => return None,
        };
        Some(Sorted {
            name: plain(name.text),
            descending,
        })
    });
    columns.collect()
}

struct Reader<'a> {
    text: &'a str,
    tokens: Vec<Token<'a>>,
    at: usize,
}

impl<'a> Reader<'a> {
    fn peek(&self) -> Option<Token<'a>> {
        self.tokens.get(self.at).copied()
    }

    /// `COLLATE` and `CHARACTER SET` belong to the type when they come right after it.
    fn begins_clause(&self) -> bool {
        const WORDS: &[&str] = &[
            "CONSTRAINT",
            "PRIMARY",
            "NOT",
            "NULL",
            "UNIQUE",
            "CHECK",
            "DEFAULT",
            "REFERENCES",
            "GENERATED",
            "AS",
            "AUTO_INCREMENT",
            "IDENTITY",
            "ROWGUIDCOL",
            "ON",
            "COMMENT",
            "INVISIBLE",
            "VIRTUAL",
            "STORED",
            "PERSISTENT",
            "COMPRESSED",
        ];
        let Some(token) = self.peek() else {
            return false;
        };
        let next = self.tokens.get(self.at + 1);
        token.kind == Kind::Comment
            || token.is(WORDS)
            // Not `timestamp with time zone`.
            || token.is(&["WITH", "WITHOUT"]) && next.is_some_and(|token| token.is(&["SYSTEM"]))
    }

    fn take(&mut self, words: &[&str]) -> bool {
        let is = self.peek().is_some_and(|token| token.is(words));
        self.at += usize::from(is);
        is
    }

    /// The text from a token to the last one read.
    fn since(&self, start: usize) -> &'a str {
        match self.tokens.get(start) {
            Some(first) if self.at > start => &self.text[first.at..self.tokens[self.at - 1].end()],
            _ => "",
        }
    }

    /// Goes over one token, or over all that is between parentheses.
    fn group(&mut self) -> &'a str {
        let start = self.at;
        let mut depth = 0;
        while let Some(token) = self.peek() {
            self.at += 1;
            match token.text {
                "(" => depth += 1,
                ")" => depth -= 1,
                _ => {}
            }
            if depth <= 0 {
                break;
            }
        }
        self.since(start)
    }

    fn is_open(&self) -> bool {
        self.peek().is_some_and(|token| token.text == "(")
    }

    /// What is between the next parentheses.
    fn inside(&mut self) -> Option<&'a str> {
        if !self.is_open() {
            return None;
        }
        let group = self.group();
        group.strip_prefix('(')?.strip_suffix(')')
    }

    fn name(&mut self) -> String {
        let token = self.peek();
        self.at += 1;
        token.map_or_else(String::new, |token| plain(token.text))
    }

    /// `ON CONFLICT IGNORE` of SQLite.
    fn conflict(&mut self) -> bool {
        let next = self.tokens.get(self.at + 1);
        let is = self.peek().is_some_and(|token| token.is(&["ON"]))
            && next.is_some_and(|token| token.is(&["CONFLICT"]));
        self.at += if is { 3 } else { 0 };
        is
    }

    /// `is_table` when it stands alone, and names its columns.
    fn clause(&mut self, is_table: bool) -> Clause {
        let start = self.at;
        let mut name = String::new();
        if self.take(&["CONSTRAINT"]) {
            // MySQL allows a constraint without a name.
            if !self.begins_clause() {
                name = self.name();
            }
        }
        let clause = self.unnamed(start, name, is_table);
        // Whatever it was, go on.
        if self.at == start {
            self.group();
            return Clause::Other(self.since(start).to_owned());
        }
        self.at = self.at.min(self.tokens.len());
        clause
    }

    fn unnamed(&mut self, start: usize, name: String, is_table: bool) -> Clause {
        let part = |kind| Part {
            name: name.clone(),
            ..Part::new(kind)
        };
        if self.take(&["NOT"]) {
            if self.take(&["NULL"]) {
                self.conflict();
                return Clause::NotNull(self.since(start).to_owned());
            }
            self.at = start;
            return Clause::Null;
        }
        if self.take(&["NULL"]) {
            return Clause::Null;
        }
        if self.take(&["AUTO_INCREMENT"]) {
            return Clause::Automatic;
        }
        if self.take(&["IDENTITY"]) {
            if self.is_open() {
                self.group();
            }
            return Clause::Automatic;
        }
        if self.take(&["DEFAULT"]) {
            let from = self.at;
            // `NULL` begins a clause too. An expression may have no parentheses around it.
            self.group();
            while let Some(next) = self.peek()
                && !self.begins_clause()
                && !next.is(&["COLLATE"])
            {
                self.group();
            }
            return Clause::Default(self.since(from).to_owned());
        }
        if self.take(&["GENERATED"]) || self.peek().is_some_and(|token| token.is(&["AS"])) {
            self.take(&["ALWAYS", "BY"]);
            self.take(&["DEFAULT"]);
            self.take(&["AS"]);
            if self.take(&["IDENTITY"]) {
                return Clause::Automatic;
            }
            self.group();
            self.take(&["STORED", "VIRTUAL", "PERSISTENT", "PERSISTED"]);
            // SQL Server says it again.
            if self.take(&["NOT"]) {
                self.take(&["NULL"]);
            }
            return Clause::Computed(self.since(start).to_owned());
        }
        if self.take(&["CHECK"]) {
            let expression = self.inside().unwrap_or_default().to_owned();
            let mut made = Part {
                expression,
                ..part(PartKind::Check)
            };
            let is_more = self.conflict() | self.hidden();
            return self.made(start, &mut made, is_more);
        }
        // PostgreSQL: a unique key with operators of its own. What follows makes it fixed.
        if is_table && self.take(&["EXCLUDE"]) {
            return Clause::Part(part(PartKind::Unique), self.since(start).to_owned());
        }
        if self.take(&["PRIMARY"]) {
            self.take(&["KEY"]);
            self.take(&["CLUSTERED"]);
            return self.key(start, part(PartKind::Primary));
        }
        if self.take(&["UNIQUE"]) {
            self.take(&["KEY", "INDEX", "NONCLUSTERED"]);
            let mut made = part(PartKind::Unique);
            // PostgreSQL: `NULLS NOT DISTINCT`
            let is_more = self.take(&["NULLS"]);
            if is_more {
                self.at += 2;
            } else if is_table && !self.is_open() {
                made.name = self.name();
            }
            let mut key = self.key(start, made);
            if let Clause::Part(made, text) = &mut key
                && is_more
            {
                made.fixed = Some(text.clone());
            }
            return key;
        }
        if is_table && self.take(&["FULLTEXT", "SPATIAL"]) {
            self.at += 1;
            let mut made = part(PartKind::Index);
            made.name = self.name();
            made.columns = self.columns().unwrap_or_default();
            return self.made(start, &mut made, true);
        }
        if is_table && self.take(&["KEY", "INDEX"]) {
            let mut made = part(PartKind::Index);
            made.name = self.name();
            return self.key(start, made);
        }
        if self.take(&["FOREIGN"]) {
            self.take(&["KEY"]);
            let columns = self.columns();
            return self.foreign(start, part(PartKind::Foreign), columns);
        }
        if self.peek().is_some_and(|token| token.is(&["REFERENCES"])) {
            return self.foreign(start, part(PartKind::Foreign), Some(vec![]));
        }
        if self.take(&["ON"]) {
            // `ON UPDATE CURRENT_TIMESTAMP(3)`
            self.at += 1;
            self.group();
        } else {
            self.take(&[
                "COMMENT",
                "COLLATE",
                "CHARACTER",
                "CHARSET",
                "WITH",
                "WITHOUT",
            ]);
            self.group();
        }
        if self.is_open() {
            self.group();
        }
        Clause::Other(self.since(start).to_owned())
    }

    fn hidden(&mut self) -> bool {
        let is = self.peek().is_some_and(|token| token.kind == Kind::Comment);
        self.at += usize::from(is);
        is
    }

    fn columns(&mut self) -> Option<Vec<Sorted>> {
        let list = self.inside()?;
        let dialect = Dialect {
            backtick_quotes: true,
            bracket_quotes: true,
            ..Dialect::default()
        };
        sorted(list, dialect)
    }

    /// What follows `PRIMARY KEY`, `UNIQUE` and `KEY name`.
    fn key(&mut self, start: usize, mut part: Part) -> Clause {
        let mut is_more = false;
        if self.is_open() {
            match self.columns() {
                Some(columns) => part.columns = columns,
                None => is_more = true,
            }
        } else {
            // Next to its column.
            self.take(&["ASC"]);
            is_more |= self.take(&["DESC"]);
        }
        is_more |= self.conflict();
        is_more |= self.take(&["AUTOINCREMENT"]);
        self.made(start, &mut part, is_more)
    }

    /// From `REFERENCES`.
    fn foreign(&mut self, start: usize, mut part: Part, columns: Option<Vec<Sorted>>) -> Clause {
        let mut is_more = columns.is_none();
        part.columns = columns.unwrap_or_default();
        self.take(&["REFERENCES"]);
        part.to.push(self.name());
        while self.peek().is_some_and(|token| token.text == ".") {
            self.at += 1;
            part.to.push(self.name());
        }
        if self.is_open() {
            let others = self.columns().unwrap_or_default();
            part.others = others.into_iter().map(|column| column.name).collect();
        }
        loop {
            if self.take(&["ON"]) {
                let is_delete = self.take(&["DELETE"]);
                if !is_delete {
                    self.take(&["UPDATE"]);
                }
                let first = self.name().to_ascii_uppercase();
                let rule = match &*first {
                    "SET" | "NO" => format!("{first} {}", self.name().to_ascii_uppercase()),
                    _ => first,
                };
                // This one is the usual one.
                let rule = if rule == "NO ACTION" {
                    String::new()
                } else {
                    rule
                };
                if is_delete {
                    part.on_delete = rule;
                } else {
                    part.on_update = rule;
                }
            } else if self.take(&["MATCH"]) {
                is_more = true;
                self.at += 1;
            } else if self.take(&["DEFERRABLE"]) {
                is_more = true;
                self.at += if self.take(&["INITIALLY"]) { 1 } else { 0 };
            } else if self.peek().is_some_and(|token| token.is(&["NOT"]))
                && self
                    .tokens
                    .get(self.at + 1)
                    .is_some_and(|t| t.is(&["DEFERRABLE"]))
            {
                // This one too.
                self.at += 2;
                self.at += if self.take(&["INITIALLY"]) { 1 } else { 0 };
            } else {
                break;
            }
        }
        self.made(start, &mut part, is_more)
    }

    /// With `is_more`, it has what the form does not show.
    fn made(&mut self, start: usize, part: &mut Part, is_more: bool) -> Clause {
        self.at = self.at.min(self.tokens.len());
        let text = self.since(start).to_owned();
        if is_more {
            part.fixed = Some(text.clone());
        }
        Clause::Part(part.clone(), text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DIALECT: Dialect = Dialect {
        backslash_escapes: false,
        backtick_quotes: true,
        bracket_quotes: true,
        dollar_quotes: false,
        nested_comments: false,
        hash_comments: false,
        spaced_dashes: false,
    };

    fn column(text: &str) -> Column {
        match item(text, DIALECT) {
            Some(Item::Column(column)) => column,
            other => panic!("{text}: {other:?}"),
        }
    }

    fn part(text: &str) -> Part {
        match item(text, DIALECT) {
            Some(Item::Table(Clause::Part(part, _))) => part,
            other => panic!("{text}: {other:?}"),
        }
    }

    #[test]
    fn cuts_around_the_parentheses() {
        let sql = "CREATE TABLE \"a(\" (a INT, -- x, y\n b TEXT DEFAULT ',)', CHECK (a IN (1, 2))) STRICT";
        let made = cut(sql, DIALECT).unwrap();
        assert_eq!(made.head, "CREATE TABLE \"a(\" (");
        assert_eq!(
            made.items,
            [
                "a INT",
                "-- x, y\n b TEXT DEFAULT ',)'",
                "CHECK (a IN (1, 2))"
            ]
        );
        assert_eq!(made.tail, ") STRICT");
        assert!(cut("CREATE VIEW v AS SELECT 1", DIALECT).is_none());
        assert!(cut("(a", DIALECT).is_none());
    }

    #[test]
    fn reads_columns() {
        let field = |text: &str| column(text).field();
        let found = field(
            "`b` timestamp(3) NULL DEFAULT CURRENT_TIMESTAMP(3) ON UPDATE CURRENT_TIMESTAMP(3)",
        );
        assert_eq!(found.type_name, "timestamp(3)");
        assert_eq!(found.default.as_deref(), Some("CURRENT_TIMESTAMP(3)"));
        assert_eq!(
            found.other.as_deref(),
            Some("ON UPDATE CURRENT_TIMESTAMP(3)")
        );
        assert!(found.nullable);

        let found = field(
            "`a` varchar(20) CHARACTER SET latin1 COLLATE latin1_swedish_ci NOT NULL DEFAULT 'x' COMMENT 'it''s, ok'",
        );
        assert_eq!(
            found.type_name,
            "varchar(20) CHARACTER SET latin1 COLLATE latin1_swedish_ci"
        );
        assert_eq!(found.default.as_deref(), Some("'x'"));
        assert_eq!(found.other.as_deref(), Some("COMMENT 'it''s, ok'"));
        assert!(!found.nullable);

        assert!(field("`id` int unsigned NOT NULL AUTO_INCREMENT").automatic);
        let default = |text: &str| field(text).default.unwrap();
        assert_eq!(default("g bit(3) DEFAULT b'101'"), "b'101'");
        assert_eq!(default("g int DEFAULT -5 NOT NULL"), "-5");
        assert_eq!(default("g int DEFAULT(1 + 2)CHECK(g > 0)"), "(1 + 2)");
        assert_eq!(default("g int DEFAULT 5 COLLATE NOCASE"), "5");
        let later = "((now())::time with time zone + '1 day'::interval)";
        let found = field(&format!(
            "g timestamp with time zone DEFAULT {later} NOT NULL"
        ));
        assert_eq!(found.type_name, "timestamp with time zone");
        assert_eq!(found.default.as_deref(), Some(later));
        assert_eq!(
            default("g date DEFAULT now()::time with time zone"),
            "now()::time with time zone"
        );
        assert!(field("a integer GENERATED BY DEFAULT AS IDENTITY NOT NULL").automatic);
        let found = field("[a] int IDENTITY(1, 1) NOT NULL CONSTRAINT [d] DEFAULT ((1))");
        assert!(found.automatic && !found.nullable);
        assert_eq!(
            (&*found.type_name, found.default.as_deref()),
            ("int", Some("((1))"))
        );
        let found = field("`f` int DEFAULT NULL /*!80023 INVISIBLE */");
        assert_eq!(found.other.as_deref(), Some("/*!80023 INVISIBLE */"));
        let found = field("c int GENERATED ALWAYS AS ((a + 1)) VIRTUAL");
        assert_eq!(
            found.computed.as_deref(),
            Some("GENERATED ALWAYS AS ((a + 1)) VIRTUAL")
        );
        let bare = field("[a ]] b]");
        assert_eq!((&*bare.name, &*bare.type_name), ("a ] b", ""));
        // Words that are names in SQLite.
        assert_eq!(field("key TEXT").type_name, "TEXT");
        assert_eq!(field("period INTEGER").name, "period");
    }

    #[test]
    fn reads_the_keys_next_to_a_column() {
        let clauses = column(
            "a INTEGER CONSTRAINT k PRIMARY KEY AUTOINCREMENT NOT NULL ON CONFLICT IGNORE UNIQUE REFERENCES p ON DELETE SET NULL COLLATE NOCASE",
        )
        .clauses;
        let [
            Clause::Part(key, text),
            Clause::NotNull(refused),
            Clause::Part(unique, _),
            Clause::Part(foreign, _),
            Clause::Other(collation),
        ] = &*clauses
        else {
            panic!("{clauses:?}");
        };
        assert_eq!(key.name, "k");
        assert_eq!(key.fixed.as_ref(), Some(text));
        assert_eq!(refused, "NOT NULL ON CONFLICT IGNORE");
        assert_eq!(unique.fixed, None);
        assert_eq!(foreign.to, ["p"]);
        assert_eq!(foreign.on_delete, "SET NULL");
        assert_eq!(collation, "COLLATE NOCASE");
    }

    #[test]
    fn reads_the_parts_of_a_table() {
        let key = part("PRIMARY KEY (`a`, `b` DESC)");
        assert_eq!(key.kind, PartKind::Primary);
        assert_eq!(key.columns[1].name, "b");
        assert!(key.columns[1].descending && key.fixed.is_none());

        let foreign = part(
            "CONSTRAINT `f` FOREIGN KEY (`a`) REFERENCES `d`.`p` (`id`) ON DELETE CASCADE ON UPDATE NO ACTION",
        );
        assert_eq!(
            (&*foreign.name, &foreign.to[..]),
            ("f", &["d".into(), "p".into()][..])
        );
        assert_eq!(foreign.others, ["id"]);
        assert_eq!((&*foreign.on_delete, &*foreign.on_update), ("CASCADE", ""));

        let check = part("CONSTRAINT `c` CHECK ((`a` > 0))");
        assert_eq!(check.expression, "(`a` > 0)");
        assert_eq!(part("KEY `k` (`a`)").name, "k");
        assert_eq!(part("UNIQUE KEY `u` (`a`)").name, "u");
        assert_eq!(
            part("CONSTRAINT [p] PRIMARY KEY CLUSTERED ([a])").fixed,
            None
        );
        // What the form cannot show.
        for fixed in [
            "KEY `k` (`a`(5))",
            "KEY `k` (((`r` + 1)))",
            "KEY `h` (`g`) USING BTREE COMMENT 'c' /*!80000 INVISIBLE */",
            "FULLTEXT KEY `ft` (`a`)",
            "CONSTRAINT `ck` CHECK ((`r` > 0)) /*!80016 NOT ENFORCED */",
            "FOREIGN KEY (a) REFERENCES p (id) DEFERRABLE INITIALLY DEFERRED",
            "UNIQUE (a) ON CONFLICT REPLACE",
            "CONSTRAINT p PRIMARY KEY NONCLUSTERED (a)",
            "CONSTRAINT p UNIQUE (a) INCLUDE (b)",
            "FOREIGN KEY (a) REFERENCES p(id) ON DELETE SET NULL (a)",
        ] {
            let found = part(fixed);
            assert_eq!(found.fixed.as_deref(), Some(fixed), "{found:?}");
        }
    }

    #[test]
    fn reads_a_table_with_its_indexes() {
        let statements = [
            "-- By (Rowdeo)\nCREATE TABLE t (a INTEGER PRIMARY KEY, b TEXT CHECK (b <> ''), UNIQUE (b))",
            "CREATE UNIQUE INDEX i ON public.t USING btree (a, b DESC)",
            "CREATE INDEX \"on\" ON t (lower(b)) WHERE a > 0",
            "CREATE TRIGGER g AFTER INSERT ON t BEGIN SELECT 1; END",
        ];
        let made = design(&statements, DIALECT, false).unwrap();
        assert_eq!(made.columns.len(), 2);
        let [key, check, unique, index, fixed] = &*made.parts else {
            panic!("{made:?}");
        };
        assert_eq!((key.kind, &*key.columns[0].name), (PartKind::Primary, "a"));
        assert_eq!(
            (check.kind, &*check.expression),
            (PartKind::Check, "b <> ''")
        );
        assert_eq!(unique.kind, PartKind::Unique);
        assert_eq!(
            (&*index.name, &*index.method, index.unique),
            ("i", "btree", true)
        );
        assert!(index.columns[1].descending && index.fixed.is_none());
        assert_eq!(
            (&*fixed.name, fixed.fixed.as_deref()),
            ("on", Some(statements[2]))
        );

        let made = design(&statements[..1], DIALECT, true).unwrap();
        assert_eq!(made.parts.len(), 1);
        assert_eq!(made.columns[1].other.as_deref(), Some("CHECK (b <> '')"));
    }
}
