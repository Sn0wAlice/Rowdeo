//! The structure of a table as a form: columns, then keys, checks and indexes. The user changes the
//! form, the driver writes the statements that make the table so, and what runs is what was
//! reviewed, on a table that did not change meanwhile.

use serde::{Deserialize, Serialize};

use crate::{
    Applied, Dialect, Driver, Error, Execution, Language, Result, Session, finish,
    lex::{Kind, tokens},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PartKind {
    Primary,
    Unique,
    Foreign,
    Check,
    Index,
}

/// What the form offers. Only what the database has, and what the driver writes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Editor {
    /// Tables have declared columns.
    pub columns: bool,
    /// A column says whether it accepts NULL. Otherwise its type does.
    pub nullable: bool,
    /// The server can number the rows in a new column.
    pub automatic: bool,
    /// And start or stop doing it in a column that exists.
    pub automatic_later: bool,
    /// The parts of a new table.
    pub create: &'static [PartKind],
    /// Those that can be added, changed and dropped later.
    pub alter: &'static [PartKind],
    /// An index can refuse the same values twice.
    pub unique_index: bool,
    /// And read a column from its last value.
    pub descending: bool,
    /// The driver writes `Field::other`, also in a new column.
    pub extras: bool,
    /// Kinds of indexes, the usual one first. Empty when the user has no choice.
    pub methods: &'static [&'static str],
    /// What a foreign key can do when the row it refers to goes away or changes.
    pub rules: &'static [&'static str],
    /// Common types, to choose from. Any other can be typed.
    pub types: &'static [&'static str],
}

/// A column.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Field {
    pub name: String,
    /// SQL, with its collation when it is not the usual one.
    pub type_name: String,
    pub nullable: bool,
    /// SQL.
    pub default: Option<String>,
    /// The server numbers the rows.
    pub automatic: bool,
    /// SQL that makes it from other columns. It can then only be renamed and dropped.
    pub computed: Option<String>,
    /// SQL of what else it has, which stays as it is.
    pub other: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Sorted {
    pub name: String,
    pub descending: bool,
}

/// A key, a check or an index. Only the fields of its kind are used.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Part {
    pub kind: PartKind,
    /// Empty when it has none, or when the database chooses it.
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub columns: Vec<Sorted>,
    /// Of an index.
    #[serde(default)]
    pub unique: bool,
    /// Of an index, among `Editor::methods` or SQL.
    #[serde(default)]
    pub method: String,
    /// The table that a foreign key refers to, as in the tree view, and its columns.
    #[serde(default)]
    pub to: Vec<String>,
    #[serde(default)]
    pub others: Vec<String>,
    /// Among `Editor::rules`. Empty for the usual one.
    #[serde(default)]
    pub on_delete: String,
    #[serde(default)]
    pub on_update: String,
    /// Of a check, in SQL.
    #[serde(default)]
    pub expression: String,
    /// Its own SQL, when it has what the form does not show: it can only stay or go.
    #[serde(default)]
    pub fixed: Option<String>,
}

impl Part {
    pub fn new(kind: PartKind) -> Self {
        Self {
            kind,
            name: String::new(),
            columns: vec![],
            unique: false,
            method: String::new(),
            to: vec![],
            others: vec![],
            on_delete: String::new(),
            on_update: String::new(),
            expression: String::new(),
            fixed: None,
        }
    }

    /// Its columns in SQL: `a, b DESC`.
    pub fn list(&self, quote: impl Fn(&str) -> String) -> String {
        let columns = self.columns.iter().map(|column| {
            let order = if column.descending { " DESC" } else { "" };
            format!("{}{order}", quote(&column.name))
        });
        columns.collect::<Vec<_>>().join(", ")
    }

    /// ` ON DELETE … ON UPDATE …`
    pub fn rules(&self) -> String {
        [("DELETE", &self.on_delete), ("UPDATE", &self.on_update)]
            .into_iter()
            .filter(|(_, rule)| !rule.is_empty())
            .map(|(event, rule)| format!(" ON {event} {rule}"))
            .collect()
    }

    /// A key or a check, as `CREATE TABLE` and `ALTER TABLE … ADD` write it. `table` names the one
    /// that a foreign key refers to.
    pub fn constraint(
        &self,
        quote: impl Fn(&str) -> String,
        table: impl Fn(&[String]) -> String,
    ) -> String {
        let name = match &*self.name {
            "" => String::new(),
            name => format!("CONSTRAINT {} ", quote(name)),
        };
        let columns = self.list(&quote);
        let what = match self.kind {
            PartKind::Primary => format!("PRIMARY KEY ({columns})"),
            PartKind::Unique | PartKind::Index => format!("UNIQUE ({columns})"),
            PartKind::Check => format!("CHECK ({})", self.expression),
            PartKind::Foreign => format!(
                "FOREIGN KEY ({columns}) REFERENCES {} ({}){}",
                table(&self.to),
                names(&self.others, &quote),
                self.rules()
            ),
        };
        format!("{name}{what}")
    }

    /// How the user knows it.
    fn title(&self) -> String {
        let kind = match self.kind {
            PartKind::Primary => "The primary key",
            PartKind::Unique => "The unique key",
            PartKind::Foreign => "The foreign key",
            PartKind::Check => "The check",
            PartKind::Index => "The index",
        };
        match &*self.name {
            "" => kind.into(),
            name => format!("{kind} “{name}”"),
        }
    }
}

/// `name, name` in SQL.
pub fn names(names: &[String], quote: impl Fn(&str) -> String) -> String {
    let names: Vec<_> = names.iter().map(|name| quote(name)).collect();
    names.join(", ")
}

/// A table as it is.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Design {
    pub columns: Vec<Field>,
    pub parts: Vec<Part>,
}

/// Something of the form, and its place in the `Design` it comes from. `None` when it is new.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Drafted<T> {
    #[serde(default)]
    pub was: Option<usize>,
    #[serde(flatten)]
    pub now: T,
}

/// A table as the user wants it.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Draft {
    pub columns: Vec<Drafted<Field>>,
    pub parts: Vec<Drafted<Part>>,
}

/// What goes from a table to its draft, in the order in which a driver can write it. For a new
/// table, `added` and `parts` hold it all.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Changes {
    pub dropped_parts: Vec<Part>,
    pub dropped: Vec<Field>,
    /// Old and new names. A name is free when its turn comes.
    pub renamed: Vec<(String, String)>,
    pub added: Vec<Field>,
    /// Both with their new name.
    pub changed: Vec<(Field, Field)>,
    /// To make, or to make again after `dropped_parts`.
    pub parts: Vec<Part>,
}

impl Changes {
    fn is_empty(&self) -> bool {
        *self == Self::default()
    }
}

/// What the driver will run.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Work {
    /// All of them, in order, with those of the transaction.
    pub statements: Vec<String>,
    /// What else changes, or takes time, and the user may not expect.
    pub notes: Vec<String>,
    /// What the table will not hold any more, or not in the same way.
    pub lost: Vec<String>,
    /// After an error, the table is as it was.
    pub all_or_nothing: bool,
}

impl Work {
    /// In a transaction, when there are several.
    pub fn whole(mut statements: Vec<String>, begin: &str) -> Self {
        if statements.len() > 1 {
            statements.insert(0, begin.to_owned());
            statements.push("COMMIT".into());
        }
        Self {
            statements,
            all_or_nothing: true,
            ..Self::default()
        }
    }

    pub fn note(&mut self, note: impl Into<String>) {
        self.notes.push(note.into());
    }
}

/// Runs `work` through an execution made for it.
pub async fn carry_out(execution: &mut dyn Execution, work: &Work) -> Result<Applied> {
    for (index, statement) in work.statements.iter().enumerate() {
        let Err(error) = finish(execution, statement).await else {
            continue;
        };
        let count = if work.all_or_nothing { 0 } else { index };
        if work.all_or_nothing && work.statements.len() > 1 {
            // Closing the connection does it too.
            finish(execution, "ROLLBACK").await.ok();
        }
        return Ok(Applied {
            count,
            error: Some(with_doubt(error)),
        });
    }
    Ok(Applied {
        count: work.statements.len(),
        error: None,
    })
}

/// A lost connection does not say what became of the last statement.
pub fn with_doubt(error: Error) -> Error {
    match error {
        lost @ Error::Connection(_) => lost
            .and("The connection was lost meanwhile: read the table again to see what was done."),
        other => other,
    }
}

fn refuse<T>(message: impl Into<String>) -> Result<T> {
    Err(Error::Unsupported(message.into()))
}

/// Refuses SQL typed by the user that would not stay in its place: what ends the statement or the
/// parentheses around it, begins another column, or hides what follows.
pub fn fragment(text: &str, dialect: Dialect) -> Result<()> {
    let mut open = vec![];
    let closed = format!("{text}\n)");
    let mut ended = false;
    for token in tokens(&closed, dialect) {
        let bad = match (token.kind, token.text) {
            _ if ended => true,
            (Kind::Comment, _) => return refuse(format!("Leave the comments out of: {text}")),
            (Kind::Symbol, "(" | "[" | "{") => {
                open.push(token.text);
                false
            }
            (Kind::Symbol, ")") if open.is_empty() => {
                ended = true;
                false
            }
            (Kind::Symbol, end @ (")" | "]" | "}")) => {
                let start = match end {
                    ")" => "(",
                    "]" => "[",
                    _ => "{",
                };
                open.pop() != Some(start)
            }
            (Kind::Symbol, ",") => open.is_empty(),
            (Kind::Symbol, ";") => true,
            _ => false,
        };
        if bad || token.text.contains('\0') {
            return refuse(format!("This is not a single piece of SQL: {text}"));
        }
        if ended && token.end() != closed.len() {
            return refuse(format!("This is not a single piece of SQL: {text}"));
        }
    }
    match ended {
        true => Ok(()),
        // A quote or a parenthesis took the end.
        false => refuse(format!("Something is not closed in: {text}")),
    }
}

/// `text` as one operand: between parentheses, unless it is a single word, number or text.
pub fn operand(text: &str, dialect: Dialect) -> String {
    let code: Vec<_> = tokens(text, dialect)
        .filter(|token| token.is_code())
        .collect();
    let is_signed = |first: &str| matches!(first, "-" | "+");
    let is_plain = match &*code {
        [_] => true,
        [sign, number] => is_signed(sign.text) && number.kind == Kind::Number,
        _ => is_enclosed(text, dialect),
    };
    if is_plain {
        text.to_owned()
    } else {
        format!("({text})")
    }
}

/// Whether one pair of parentheses holds it all.
pub fn is_enclosed(text: &str, dialect: Dialect) -> bool {
    let mut depth = 0;
    let code: Vec<_> = tokens(text, dialect)
        .filter(|token| token.is_code())
        .collect();
    let last = code.len().saturating_sub(1);
    code.iter().enumerate().all(|(index, token)| {
        match token.text {
            "(" => depth += 1,
            ")" => depth -= 1,
            _ => {}
        }
        (depth > 0) != (index == last)
    }) && !code.is_empty()
}

fn check_name(name: &str) -> Result<()> {
    if name.contains('\0') {
        return refuse("A name cannot hold a zero character.");
    }
    Ok(())
}

/// Compares the draft with the table that it comes from, and refuses what the database would take
/// in another way than the user meant. `known` is empty for a new table.
pub fn changes(
    editor: &Editor,
    dialect: Option<Dialect>,
    path: &[String],
    known: &Design,
    draft: &Draft,
    create: bool,
) -> Result<Changes> {
    let gone = || Error::Unsupported("The table is not as it was read: open it again.".into());
    let allowed = if create { editor.create } else { editor.alter };
    let sql = |text: &str| dialect.map_or(Ok(()), |dialect| fragment(text, dialect));
    let mut changes = Changes::default();

    let mut kept = vec![None; known.columns.len()];
    let mut taken: Vec<&str> = vec![];
    for Drafted { was, now } in &draft.columns {
        let name = &*now.name;
        check_name(name)?;
        if name.trim().is_empty() {
            return refuse("Every column needs a name.");
        }
        if taken.contains(&name) {
            return refuse(format!("Two columns are named “{name}”."));
        }
        taken.push(name);
        let mut now = now.clone();
        now.type_name = now.type_name.trim().to_owned();
        now.default = now.default.filter(|value| !value.trim().is_empty());
        let old = match was {
            Some(at) => {
                let place = kept.get_mut(*at).ok_or_else(gone)?;
                if place.replace(name.to_owned()).is_some() {
                    return Err(gone());
                }
                Some(&known.columns[*at])
            }
            None => None,
        };
        // Neither is in the form.
        now.computed = old.and_then(|old| old.computed.clone());
        if !editor.extras {
            now.other = old.and_then(|old| old.other.clone());
        }
        let same = old.map(|old| Field {
            name: name.to_owned(),
            ..old.clone()
        });
        if same.as_ref() == Some(&now) {
            continue;
        }
        if now.computed.is_some() {
            return refuse(format!(
                "“{name}” is made from other columns: it can only be renamed or dropped."
            ));
        }
        if now.automatic && now.default.is_some() {
            return refuse(format!(
                "“{name}” is numbered by the server: it has no other default value."
            ));
        }
        let later = same.as_ref().map(|same| same.automatic);
        if later.map_or(now.automatic && !editor.automatic, |old| {
            old != now.automatic && !editor.automatic_later
        }) {
            return refuse(format!(
                "The server cannot start or stop numbering the rows in “{name}”."
            ));
        }
        let old_type = same.as_ref().map(|same| &same.type_name);
        if old_type != Some(&now.type_name) {
            sql(&now.type_name)?;
        }
        if let Some(value) = &now.default
            && same.as_ref().and_then(|same| same.default.as_ref()) != Some(value)
        {
            sql(value)?;
        }
        if let Some(other) = &now.other
            && same.as_ref().and_then(|same| same.other.as_ref()) != Some(other)
        {
            sql(other)?;
        }
        match same {
            Some(old) => changes.changed.push((old, now)),
            None => changes.added.push(now),
        }
    }

    let mut waiting = vec![];
    for (old, new) in known.columns.iter().zip(&kept) {
        match new {
            None => changes.dropped.push(old.clone()),
            Some(new) if *new != old.name => waiting.push((old.name.clone(), new.clone())),
            Some(_) => {}
        }
    }
    // Two columns can pass a name on, but not swap theirs.
    while !waiting.is_empty() {
        let is_free = |new: &str| waiting.iter().all(|(old, _)| old != new);
        let Some(next) = waiting.iter().position(|(_, new)| is_free(new)) else {
            return refuse(format!(
                "“{}” and “{}” swap names: give one of them another name first.",
                waiting[0].0, waiting[0].1
            ));
        };
        changes.renamed.push(waiting.remove(next));
    }
    if !editor.columns
        && !(changes.added.is_empty() && changes.dropped.is_empty() && changes.changed.is_empty())
    {
        return refuse("This database has no declared columns.");
    }

    let renamed = |name: &str| {
        let known = changes.renamed.iter().find(|(old, _)| old == name);
        known.map_or_else(|| name.to_owned(), |(_, new)| new.clone())
    };
    let mut stays = vec![false; known.parts.len()];
    let mut primary = 0;
    for Drafted { was, now } in &draft.parts {
        primary += usize::from(now.kind == PartKind::Primary);
        let old = match was {
            Some(at) => {
                let place = stays.get_mut(*at).ok_or_else(gone)?;
                if std::mem::replace(place, true) {
                    return Err(gone());
                }
                Some(&known.parts[*at])
            }
            None => None,
        };
        // Columns that take a new name keep their parts.
        let same = old.map(|old| {
            let mut same = old.clone();
            for column in &mut same.columns {
                column.name = renamed(&column.name);
            }
            if same.to == path {
                same.others = same.others.iter().map(|name| renamed(name)).collect();
            }
            same
        });
        let mut now = now.clone();
        now.expression = now.expression.trim().to_owned();
        if let Some(fixed) = same.as_ref().filter(|same| same.fixed.is_some()) {
            now = fixed.clone();
        }
        let missing = now.columns.iter().map(|column| &column.name);
        // The names of a fixed part are for the reader, and may be expressions.
        let missing = missing.chain(now.others.iter().filter(|_| now.to == path));
        if let Some(name) = missing
            .into_iter()
            .find(|name| editor.columns && !taken.contains(&name.as_str()))
            && (now.fixed.is_none() || changes.dropped.iter().any(|field| field.name == *name))
        {
            return refuse(format!(
                "{} uses “{name}”, which is not a column of the table any more. Change it or remove it too.",
                now.title()
            ));
        }
        if same.as_ref() == Some(&now) {
            continue;
        }
        check_part(&now, editor, allowed, &sql)?;
        if let Some(at) = was {
            stays[*at] = false;
        }
        changes.parts.push(now);
    }
    if primary > 1 {
        return refuse("A table has one primary key.");
    }
    let left = known.parts.iter().zip(&stays).filter(|(_, stays)| !**stays);
    changes.dropped_parts = left.map(|(part, _)| part.clone()).collect();
    if let Some(part) = changes
        .dropped_parts
        .iter()
        .find(|p| !allowed.contains(&p.kind))
    {
        return refuse(format!(
            "{} cannot be changed once the table exists.",
            part.title()
        ));
    }
    if create && editor.columns && changes.added.is_empty() {
        return refuse("A table needs a column.");
    }
    // Foreign keys need the keys of the table, when they refer to it.
    changes
        .parts
        .sort_by_key(|part| part.kind == PartKind::Foreign);
    changes
        .dropped_parts
        .sort_by_key(|part| part.kind != PartKind::Foreign);
    if changes.is_empty() && !create {
        return refuse("Nothing changed.");
    }
    Ok(changes)
}

fn check_part(
    part: &Part,
    editor: &Editor,
    allowed: &[PartKind],
    sql: &impl Fn(&str) -> Result<()>,
) -> Result<()> {
    let title = part.title();
    if !allowed.contains(&part.kind) || part.unique && !editor.unique_index {
        return refuse(format!("{title} cannot be made here."));
    }
    // It has no form.
    if part.fixed.is_some() {
        return refuse(format!("{title} can only stay or go."));
    }
    check_name(&part.name)?;
    if part.kind == PartKind::Check {
        if part.expression.is_empty() {
            return refuse(format!("{title} needs a condition."));
        }
        return sql(&part.expression);
    }
    if part.columns.is_empty() {
        return refuse(format!("{title} needs a column."));
    }
    for (index, column) in part.columns.iter().enumerate() {
        check_name(&column.name)?;
        if part.columns[..index]
            .iter()
            .any(|own| own.name == column.name)
        {
            return refuse(format!("{title} has “{}” twice.", column.name));
        }
    }
    if part.kind == PartKind::Index {
        return sql(&part.method);
    }
    if part.kind == PartKind::Foreign {
        if part.to.is_empty() || part.others.len() != part.columns.len() {
            return refuse(format!(
                "{title} needs a table, and one of its columns for each of its own."
            ));
        }
        for rule in [&part.on_delete, &part.on_update] {
            if !rule.is_empty() && !editor.rules.contains(&&**rule) {
                return refuse(format!("This database does not know ON DELETE {rule}."));
            }
        }
    }
    Ok(())
}

/// What the user sees before it runs.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Order {
    /// Of the table. A new one is not there yet.
    pub path: Vec<String>,
    pub create: bool,
    pub draft: Draft,
    /// How the table was when the form was filled. Empty for a new one.
    pub state: String,
}

/// The table at `path`, with what tells later that it changed.
pub async fn read(session: &dyn Session, path: &[String]) -> Result<(Design, String)> {
    // In this order, a change made in between is noticed.
    let state = session.state(path).await?;
    let state = state
        .ok_or_else(|| Error::Unsupported("It is not there any more: refresh the tree.".into()))?;
    Ok((session.design(path).await?, state))
}

async fn prepare(
    driver: &dyn Driver,
    editor: &Editor,
    session: &dyn Session,
    order: &Order,
) -> Result<(Changes, Work)> {
    let Order {
        path,
        create,
        draft,
        state,
    } = order;
    let name = path.last().map_or("", String::as_str);
    check_name(name)?;
    if name.trim().is_empty() {
        return refuse("Give the table a name.");
    }
    let known = if *create {
        if session.state(path).await.ok().flatten().is_some() {
            return refuse(format!("There is already something named “{name}”."));
        }
        Design::default()
    } else {
        let (known, now) = read(session, path).await?;
        if now != *state {
            return refuse(
                "The table changed since you opened it here. Nothing was done: read it again, then make your changes.",
            );
        }
        known
    };
    write(driver, editor, session, path, &known, draft, *create).await
}

/// The statements that make a table as its draft, and what they do. Writes nothing.
pub(crate) async fn write(
    driver: &dyn Driver,
    editor: &Editor,
    session: &dyn Session,
    path: &[String],
    known: &Design,
    draft: &Draft,
    create: bool,
) -> Result<(Changes, Work)> {
    let syntax = driver.syntax();
    let dialect = (syntax.language == Language::Sql).then(|| driver.dialect());
    let changes = changes(editor, dialect, path, known, draft, create)?;
    let mut work = session.plan_design(path, known, &changes, create).await?;
    let dropped = changes.dropped.iter();
    let mut lost: Vec<_> = dropped
        .map(|field| format!("The values of “{}” are deleted.", field.name))
        .collect();
    for (old, new) in &changes.changed {
        if old.type_name != new.type_name {
            lost.push(format!(
                "The values of “{}” are converted from {} to {}, and may lose some of what they are.",
                new.name, old.type_name, new.type_name
            ));
        }
    }
    lost.append(&mut work.lost);
    work.lost = lost;
    Ok((changes, work))
}

/// Writes nothing.
pub async fn review(
    driver: &dyn Driver,
    editor: &Editor,
    session: &dyn Session,
    order: &Order,
) -> Result<Work> {
    Ok(prepare(driver, editor, session, order).await?.1)
}

/// Runs the statements that were reviewed, or nothing. `Applied` counts those that stay.
// ponytail: as in `action::run`, a change made in the last few milliseconds is not seen.
pub async fn run(
    driver: &dyn Driver,
    editor: &Editor,
    session: &dyn Session,
    order: &Order,
    statements: &[String],
) -> Result<Applied> {
    let (changes, work) = prepare(driver, editor, session, order).await?;
    if work.statements != statements {
        return refuse(
            "What you reviewed is not what would run now. Nothing was done: review it again.",
        );
    }
    session.reshape(&order.path, &changes, &work).await
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: &[PartKind] = &[
        PartKind::Primary,
        PartKind::Unique,
        PartKind::Foreign,
        PartKind::Check,
        PartKind::Index,
    ];
    const EDITOR: Editor = Editor {
        columns: true,
        nullable: true,
        automatic: true,
        automatic_later: false,
        create: ALL,
        alter: ALL,
        unique_index: true,
        descending: true,
        extras: false,
        methods: &[],
        rules: &["CASCADE"],
        types: &[],
    };

    fn field(name: &str) -> Field {
        Field {
            name: name.into(),
            type_name: "int".into(),
            ..Field::default()
        }
    }

    fn index(name: &str, columns: &[&str]) -> Part {
        let columns = columns.iter().map(|name| Sorted {
            name: (*name).into(),
            descending: false,
        });
        Part {
            name: name.into(),
            columns: columns.collect(),
            ..Part::new(PartKind::Index)
        }
    }

    fn was<T>(at: usize, now: T) -> Drafted<T> {
        Drafted { was: Some(at), now }
    }

    fn compare(known: &Design, draft: Draft) -> Result<Changes> {
        let path = ["t".to_owned()];
        changes(
            &EDITOR,
            Some(Dialect::default()),
            &path,
            known,
            &draft,
            false,
        )
    }

    fn known() -> Design {
        Design {
            columns: vec![field("a"), field("b"), field("c")],
            parts: vec![index("i", &["a", "b"])],
        }
    }

    #[test]
    fn says_only_what_changes() {
        let known = known();
        let mut wide = field("c2");
        wide.type_name = "bigint".into();
        let draft = Draft {
            // `b` takes the name that `a` leaves.
            columns: vec![
                was(0, field("x")),
                was(1, field("a")),
                was(2, wide.clone()),
                Drafted {
                    was: None,
                    now: field("d"),
                },
            ],
            parts: vec![was(0, index("i", &["x", "a"]))],
        };
        let changes = compare(&known, draft).unwrap();
        let pairs = [("a", "x"), ("b", "a"), ("c", "c2")];
        assert_eq!(changes.renamed, pairs.map(|(a, b)| (a.into(), b.into())));
        assert_eq!(changes.changed, [(field("c2"), wide)]);
        assert_eq!(changes.added, [field("d")]);
        assert!(changes.parts.is_empty() && changes.dropped_parts.is_empty());
    }

    #[test]
    fn makes_again_a_part_that_changes() {
        let columns = || {
            (0..3)
                .map(|at| was(at, known().columns[at].clone()))
                .collect()
        };
        let draft = Draft {
            columns: columns(),
            parts: vec![was(0, index("i", &["b"]))],
        };
        let changes = compare(&known(), draft).unwrap();
        assert_eq!(changes.dropped_parts, known().parts);
        assert_eq!(changes.parts, [index("i", &["b"])]);
        let same = Draft {
            columns: columns(),
            parts: vec![was(0, index("i", &["a", "b"]))],
        };
        assert!(compare(&known(), same).is_err());
    }

    #[test]
    fn refuses_what_is_not_meant() {
        let bad = |columns: Vec<Drafted<Field>>, parts: Vec<Drafted<Part>>| {
            compare(&known(), Draft { columns, parts })
                .unwrap_err()
                .to_string()
        };
        let index = || vec![was(0, index("i", &["a", "b"]))];
        // The index would silently go, or lose a column.
        let without = bad(vec![was(0, field("a")), was(2, field("c"))], index());
        assert!(without.contains("uses “b”"), "{without}");
        let swap = vec![was(0, field("b")), was(1, field("a")), was(2, field("c"))];
        assert!(bad(swap, vec![]).contains("swap"));
        let twice = vec![was(0, field("a")), was(0, field("b"))];
        assert!(bad(twice, vec![]).contains("open it again"));
        let same = vec![was(0, field("a")), was(1, field("a"))];
        assert!(bad(same, vec![]).contains("Two columns"));
    }

    #[test]
    fn keeps_typed_sql_in_its_place() {
        let dialect = Dialect {
            nested_comments: true,
            dollar_quotes: true,
            ..Dialect::default()
        };
        for good in [
            "numeric(10, 2)",
            "'a;b, -- c'",
            "ARRAY[1, 2]",
            "a > 0 AND (b OR c)",
            "",
        ] {
            fragment(good, dialect).unwrap();
        }
        for bad in [
            "int; DROP TABLE t",
            "int, b int",
            "0)",
            "0) CHECK (1",
            "(0",
            "'x",
            "$$x",
            "0 -- x",
            "0 /* x",
            "[1)",
            "0) x",
        ] {
            fragment(bad, dialect).unwrap_err();
        }
    }

    #[test]
    fn encloses_only_expressions() {
        let dialect = Dialect::default();
        for same in ["1", "-1", "'a b'", "(a + b)", "((a) + (b))", "NULL"] {
            assert_eq!(operand(same, dialect), same);
        }
        assert_eq!(operand("now()", dialect), "(now())");
        assert_eq!(operand("(a) + (b)", dialect), "((a) + (b))");
    }
}
