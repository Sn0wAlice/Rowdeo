//! Compares two tables of the same kind of database, column by column and part by part, and makes
//! the draft that brings one to the other. The draft then goes through `design`, like any other:
//! nothing runs from here. What the form cannot write is said, and never written halfway.

use serde::{Deserialize, Serialize};

use crate::{
    Design, Dialect, Driver, Editor, Error, Field, Language, Part, PartKind, Result, Session, Work,
    ddl,
    design::{self, Draft, Drafted},
    lex::{Kind, tokens},
};

/// What differs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum What {
    Column,
    /// What comes after the columns: an engine, partitions…
    Options,
    #[serde(untagged)]
    Part(PartKind),
}

/// Something that is not the same on both sides.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Difference {
    pub what: What,
    /// Empty when it has none.
    pub name: String,
    /// As the user reads it. `None` on the side that does not have it.
    pub source: Option<String>,
    pub target: Option<String>,
    /// Why Rowdeo does not write the SQL.
    pub reason: Option<String>,
    /// Its place in both designs.
    #[serde(skip)]
    places: (Option<usize>, Option<usize>),
}

/// A table of a session.
#[derive(Clone, Copy)]
pub struct Place<'a> {
    pub session: &'a dyn Session,
    pub path: &'a [String],
}

impl Place<'_> {
    fn parent(&self) -> &[String] {
        &self.path[..self.path.len().saturating_sub(1)]
    }
}

/// How to write what both sides have.
#[derive(Clone, Copy)]
pub struct Rules<'a> {
    pub driver: &'a dyn Driver,
    pub editor: &'a Editor,
}

/// What two tables do not have in common.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Gap {
    /// Empty when the target is not there.
    pub differences: Vec<Difference>,
    /// Why Rowdeo cannot make the whole table, when it is not there.
    pub reason: Option<String>,
    /// The other tables that the source refers to, where they would be on the side of the target.
    pub refers: Vec<Vec<String>>,
    /// How both were.
    pub state: [String; 2],
}

/// What to bring to the target.
#[derive(Debug, Clone, Deserialize)]
pub struct Wish {
    /// The target is not there: make all of it.
    #[serde(skip)]
    pub create: bool,
    /// Places among the differences.
    pub chosen: Vec<usize>,
    /// Tables that are not there yet: the foreign keys to them are left out.
    pub without: Vec<Vec<String>>,
    pub state: [String; 2],
}

/// For the user to read, and for the form of the table.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Aligned {
    pub draft: Draft,
    #[serde(flatten)]
    pub work: Work,
    /// What the new table will not have.
    pub left_out: Vec<String>,
    /// The other tables that its new foreign keys refer to.
    pub refers: Vec<Vec<String>>,
}

/// One side, written as if it were next to the target.
struct Side {
    design: Design,
    options: String,
    state: String,
}

async fn read(rules: Rules<'_>, place: Place<'_>, parent: &[String]) -> Result<Side> {
    let Rules { driver, .. } = rules;
    let dialect = driver.dialect();
    let is_sql = driver.syntax().language == Language::Sql;
    let gone = || Error::Unsupported("It is not there any more: compare again.".into());
    let state = place.session.state(place.path).await?.ok_or_else(gone)?;
    let mut design = place.session.full_design(place.path).await?;
    let own = place.parent();
    let schemas = own.last().zip(parent.last()).filter(|_| is_sql);
    let schemas = schemas.map(|(own, wanted)| (own.as_str(), driver.quote(wanted)));
    let rename = |text: &mut String| {
        if let Some((own, wanted)) = &schemas {
            *text = renamed(text, dialect, own, Some(wanted));
        }
    };
    for field in &mut design.columns {
        rename(&mut field.type_name);
        for text in [&mut field.default, &mut field.computed, &mut field.other] {
            text.iter_mut().for_each(rename);
        }
    }
    for part in &mut design.parts {
        rename(&mut part.expression);
        // Never written, only compared: some servers leave the schema out for one of them.
        if let Some((fixed, (own, _))) = part.fixed.as_mut().zip(schemas.as_ref()) {
            *fixed = renamed(fixed, dialect, own, None);
        }
        // From the last thing that both have in common: a schema next to it, or the same database.
        if let Some(common) = (1..=own.len())
            .rev()
            .find(|&n| part.to.starts_with(&own[..n]))
        {
            part.to.splice(..common, parent[..common].iter().cloned());
        }
    }
    let options = if is_sql {
        options(&state, dialect)
    } else {
        String::new()
    };
    Ok(Side {
        design,
        options,
        state,
    })
}

/// What a statement says of its table around the columns.
fn options(sql: &str, dialect: Dialect) -> String {
    let Some(made) = ddl::cut(sql, dialect) else {
        return String::new();
    };
    let kind = tokens(made.head, dialect).filter(|token| token.is(&["UNLOGGED"]));
    let kind = kind.map(|token| token.text);
    let tail = tokens(&made.tail[1..], dialect).take_while(|token| token.text != ";");
    let text: String = kind.chain(tail.map(|token| token.text)).collect();
    text.trim().to_owned()
}

/// `own.name` becomes `wanted.name`, also in the text that names a sequence, or `name` alone.
/// `wanted` is quoted.
fn renamed(text: &str, dialect: Dialect, own: &str, wanted: Option<&str>) -> String {
    let all: Vec<_> = tokens(text, dialect).collect();
    let is = |at: Option<usize>, text: &str| {
        at.and_then(|at| all.get(at))
            .is_some_and(|token| token.text.eq_ignore_ascii_case(text))
    };
    let is_schema = |at: usize| {
        matches!(all[at].kind, Kind::Word | Kind::Name)
            && ddl::plain(all[at].text) == own
            && is(Some(at + 1), ".")
            && !is(at.checked_sub(1), ".")
    };
    let pieces = all.iter().enumerate().map(|(at, token)| match token.kind {
        _ if is_schema(at) => wanted.unwrap_or_default().to_owned(),
        _ if wanted.is_none() && at > 0 && is_schema(at - 1) => String::new(),
        Kind::Text if at > 1 && is(Some(at - 1), "(") && is(Some(at - 2), "nextval") => {
            let inside = renamed(&ddl::plain(token.text), dialect, own, wanted);
            format!("'{}'", inside.replace('\'', "''"))
        }
        _ => token.text.to_owned(),
    });
    pieces.collect()
}

/// A column as it can be written where it is not yet, or why not.
fn fresh(rules: Rules<'_>, table: &str, field: &Field) -> Result<Field, String> {
    let Rules { driver, editor } = rules;
    if let Some(computed) = &field.computed {
        return Err(format!("It is made from other columns: {computed}"));
    }
    if let Some(other) = field.other.as_ref().filter(|_| !editor.extras) {
        return Err(format!("It has what the form does not write: {other}"));
    }
    if field.automatic && !editor.automatic {
        return Err("The server numbers its rows.".into());
    }
    if uses_sequence(field, driver.dialect()) {
        return driver.numbered(table, field).ok_or_else(|| SEQUENCE.into());
    }
    Ok(field.clone())
}

const SEQUENCE: &str = "Its default value comes from a sequence, which Rowdeo does not compare.";

fn uses_sequence(field: &Field, dialect: Dialect) -> bool {
    let default = field.default.as_deref().unwrap_or_default();
    // SQL Server says `NEXT VALUE FOR`.
    tokens(default, dialect).any(|token| token.is(&["NEXTVAL", "NEXT"]))
}

/// Why a column that both have cannot become the other.
fn unchangeable(rules: Rules<'_>, new: &Field, old: &Field) -> Option<String> {
    let Rules { driver, editor } = rules;
    let reason = if new.computed.is_some() || old.computed.is_some() {
        "A column made from others cannot be changed in place."
    } else if new.other != old.other && !editor.extras {
        "They differ by what the form does not write."
    } else if new.automatic != old.automatic && !editor.automatic_later {
        "The server cannot start or stop numbering the rows of a column."
    } else if new.default != old.default && uses_sequence(new, driver.dialect()) {
        SEQUENCE
    } else {
        return None;
    };
    Some(reason.into())
}

/// Why a key, a check or an index cannot be made.
fn unwritable(editor: &Editor, kinds: &[PartKind], part: &Part) -> Option<String> {
    let reason = if !kinds.contains(&part.kind) {
        "It can only be made with the table."
    } else if part.fixed.is_some() {
        "It has what the form does not write."
    } else if part.unique && !editor.unique_index {
        "The form does not write unique indexes here."
    } else if part.kind == PartKind::Foreign && part.others.len() != part.columns.len() {
        "It does not say which columns it refers to."
    } else {
        return None;
    };
    Some(reason.into())
}

fn told(field: &Field) -> String {
    let mut text = field.type_name.clone();
    let mut say = |more: &str| {
        text.push(' ');
        text.push_str(more);
    };
    if !field.nullable {
        say("NOT NULL");
    }
    if let Some(value) = &field.default {
        say(&format!("DEFAULT {value}"));
    }
    if field.automatic {
        say("(numbered by the server)");
    }
    for more in [&field.computed, &field.other].into_iter().flatten() {
        say(more);
    }
    text.trim().to_owned()
}

fn said(part: &Part) -> String {
    if let Some(fixed) = &part.fixed {
        return fixed.clone();
    }
    if part.kind == PartKind::Check {
        return part.expression.clone();
    }
    let mut text = format!("({})", part.list(str::to_owned));
    if part.unique {
        text.insert_str(0, "unique ");
    }
    if part.kind == PartKind::Foreign {
        let others = part.others.join(", ");
        text.push_str(&format!(" → {} ({others})", part.to.join(".")));
        text.push_str(&part.rules());
    }
    if !part.method.is_empty() {
        text.push_str(&format!(" {}", part.method));
    }
    text
}

fn unnamed(part: &Part) -> Part {
    Part {
        name: String::new(),
        ..part.clone()
    }
}

/// The parts of both sides that are the same one. A name that differs alone does not count: many
/// servers choose it.
fn pairs(editor: &Editor, source: &[Part], target: &[Part]) -> Vec<(usize, usize)> {
    let is_alone = |part: &Part| {
        // A collection has one rule.
        part.kind == PartKind::Primary || part.kind == PartKind::Check && !editor.columns
    };
    // From the surest way to know it to the last one.
    let is_same = |way: usize, a: &Part, b: &Part| match way {
        0 => a == b,
        1 => unnamed(a) == unnamed(b),
        _ => a.kind == b.kind && (is_alone(a) || !a.name.is_empty() && a.name == b.name),
    };
    let mut found: Vec<(usize, usize)> = vec![];
    for way in 0..3 {
        for (at, part) in source.iter().enumerate() {
            if found.iter().any(|pair| pair.0 == at) {
                continue;
            }
            let mut others = target.iter().enumerate();
            let other = others.find(|(own, other)| {
                is_same(way, part, other) && !found.iter().any(|p| p.1 == *own)
            });
            found.extend(other.map(|(own, _)| (at, own)));
        }
    }
    found
}

/// The order of the columns does not count.
fn differences(rules: Rules<'_>, table: &str, source: &Side, target: &Side) -> Vec<Difference> {
    let editor = rules.editor;
    let mut found = vec![];
    let mut absent = vec![];
    let (new, old) = (&source.design, &target.design);
    for (at, field) in new.columns.iter().enumerate() {
        let own = old.columns.iter().position(|own| own.name == field.name);
        let was = own.map(|own| &old.columns[own]);
        if was == Some(field) {
            continue;
        }
        let reason = match was {
            Some(was) => unchangeable(rules, field, was),
            None => fresh(rules, table, field).err(),
        };
        if was.is_none() && reason.is_some() {
            absent.push(&field.name);
        }
        found.push(Difference {
            what: What::Column,
            name: field.name.clone(),
            source: Some(told(field)),
            target: was.map(told),
            reason,
            places: (Some(at), own),
        });
    }
    for (own, field) in old.columns.iter().enumerate() {
        if !new.columns.iter().any(|new| new.name == field.name) {
            found.push(Difference {
                what: What::Column,
                name: field.name.clone(),
                source: None,
                target: Some(told(field)),
                reason: None,
                places: (None, Some(own)),
            });
        }
    }

    let pairs = pairs(editor, &new.parts, &old.parts);
    for (at, part) in new.parts.iter().enumerate() {
        let own = pairs.iter().find(|pair| pair.0 == at).map(|pair| pair.1);
        let was = own.map(|own| &old.parts[own]);
        if was.is_some_and(|was| unnamed(was) == unnamed(part)) {
            continue;
        }
        let mut columns = part.columns.iter();
        let missing = columns.find(|column| absent.contains(&&column.name));
        let missing = missing
            .map(|column| format!("It uses “{}”, which Rowdeo does not write.", column.name));
        found.push(Difference {
            what: What::Part(part.kind),
            name: part.name.clone(),
            source: Some(said(part)),
            target: was.map(said),
            reason: unwritable(editor, editor.alter, part).or(missing),
            places: (Some(at), own),
        });
    }
    for (own, part) in old.parts.iter().enumerate() {
        if !pairs.iter().any(|pair| pair.1 == own) {
            let can = editor.alter.contains(&part.kind);
            found.push(Difference {
                what: What::Part(part.kind),
                name: part.name.clone(),
                source: None,
                target: Some(said(part)),
                reason: (!can).then(|| "It cannot be dropped from a table that exists.".into()),
                places: (None, Some(own)),
            });
        }
    }
    if source.options != target.options {
        found.push(Difference {
            what: What::Options,
            name: String::new(),
            source: Some(source.options.clone()),
            target: Some(target.options.clone()),
            reason: Some("The form does not write what comes after the columns.".into()),
            places: (None, None),
        });
    }
    found
}

/// All of a table that is not there, and what it will not have.
fn whole(
    rules: Rules<'_>,
    table: &str,
    source: &Side,
    without: &[Vec<String>],
) -> Result<(Draft, Vec<String>)> {
    let editor = rules.editor;
    let refuse = |what: String, why: String| {
        Error::Unsupported(format!(
            "Rowdeo cannot make this table: {what}. {why}\nStart from its definition instead, in the menu of the table."
        ))
    };
    let mut draft = Draft::default();
    let mut left_out = vec![];
    for field in &source.design.columns {
        let now = fresh(rules, table, field)
            .map_err(|why| refuse(format!("the column “{}”", field.name), why))?;
        draft.columns.push(Drafted { was: None, now });
    }
    for part in &source.design.parts {
        let why = unwritable(editor, editor.create, part).or_else(|| {
            let is_early = part.kind == PartKind::Foreign && without.contains(&part.to);
            is_early.then(|| "The table that it refers to is not there yet.".into())
        });
        match why {
            None => draft.parts.push(Drafted {
                was: None,
                now: part.clone(),
            }),
            // The rest would accept rows that this table refuses.
            Some(why) if part.kind == PartKind::Primary => {
                return Err(refuse(format!("its primary key, {}", said(part)), why));
            }
            Some(why) => left_out.push(format!("{} {}: {why}", part.name, said(part))),
        }
    }
    if !source.options.is_empty() {
        left_out.push(source.options.clone());
    }
    Ok((draft, left_out))
}

/// The target with the differences that the user chose.
fn bring(
    rules: Rules<'_>,
    table: &str,
    source: &Design,
    (old_design, known): (&Design, &Design),
    wanted: &[&Difference],
) -> Result<Draft> {
    fn kept<T: Clone>(items: &[T]) -> Vec<Option<Drafted<T>>> {
        let items = items.iter().cloned().enumerate();
        items
            .map(|(at, now)| Some(Drafted { was: Some(at), now }))
            .collect()
    }
    let mut columns = kept(&known.columns);
    let mut parts = kept(&known.parts);
    for wanted in wanted {
        if let Some(reason) = &wanted.reason {
            return Err(Error::Unsupported(format!("“{}”: {reason}", wanted.name)));
        }
        let (new, old) = wanted.places;
        if wanted.what == What::Column {
            let now = match (new.map(|at| &source.columns[at]), old) {
                (None, _) => None,
                (Some(field), Some(own)) => {
                    let mut field = field.clone();
                    let (old, known) = (&old_design.columns[own], &known.columns[own]);
                    // Only named in full to be compared.
                    if field.type_name == old.type_name {
                        field.type_name.clone_from(&known.type_name);
                    }
                    if field.default == old.default {
                        field.default.clone_from(&known.default);
                    }
                    Some(field)
                }
                (Some(field), None) => {
                    Some(fresh(rules, table, field).map_err(Error::Unsupported)?)
                }
            };
            place(&mut columns, old, now);
        } else {
            place(&mut parts, old, new.map(|at| source.parts[at].clone()));
        }
    }
    Ok(Draft {
        columns: columns.into_iter().flatten().collect(),
        parts: parts.into_iter().flatten().collect(),
    })
}

fn place<T>(items: &mut Vec<Option<Drafted<T>>>, was: Option<usize>, now: Option<T>) {
    let now = now.map(|now| Drafted { was, now });
    match was {
        Some(at) => items[at] = now,
        None => items.push(now),
    }
}

fn name_of(path: &[String]) -> &str {
    path.last().map_or("", String::as_str)
}

/// The other tables that these parts refer to.
fn refers<'a>(parts: impl Iterator<Item = &'a Part>, own: &[String]) -> Vec<Vec<String>> {
    let mut found: Vec<Vec<String>> = vec![];
    for part in parts.filter(|part| part.kind == PartKind::Foreign && part.to != own) {
        if !found.contains(&part.to) {
            found.push(part.to.clone());
        }
    }
    found
}

/// Reads both tables. With `create`, the target is not there: `target` says where it would be.
pub async fn compare(
    rules: Rules<'_>,
    source: Place<'_>,
    target: Place<'_>,
    create: bool,
) -> Result<Gap> {
    let table = name_of(target.path);
    let new = read(rules, source, target.parent()).await?;
    let refers = refers(new.design.parts.iter(), target.path);
    if create {
        let reason = whole(rules, table, &new, &[]).err();
        return Ok(Gap {
            differences: vec![],
            reason: reason.map(|reason| reason.to_string()),
            refers,
            state: [new.state, String::new()],
        });
    }
    let old = read(rules, target, target.parent()).await?;
    Ok(Gap {
        differences: differences(rules, table, &new, &old),
        reason: None,
        refers,
        state: [new.state, old.state],
    })
}

/// The statements that bring the target to the source. Writes nothing.
pub async fn align(
    rules: Rules<'_>,
    source: Place<'_>,
    target: Place<'_>,
    wish: &Wish,
) -> Result<Aligned> {
    let Rules { driver, editor } = rules;
    let table = name_of(target.path);
    let changed = || {
        Error::Unsupported("A table changed since they were compared: compare them again.".into())
    };
    let new = read(rules, source, target.parent()).await?;
    let mut known = Design::default();
    let (draft, left_out) = if wish.create {
        if new.state != wish.state[0] {
            return Err(changed());
        }
        whole(rules, table, &new, &wish.without)?
    } else {
        let old = read(rules, target, target.parent()).await?;
        if [&new.state, &old.state] != [&wish.state[0], &wish.state[1]] {
            return Err(changed());
        }
        let all = differences(rules, table, &new, &old);
        let wanted = wish.chosen.iter().map(|&at| all.get(at));
        let wanted: Vec<_> = wanted.collect::<Option<_>>().ok_or_else(changed)?;
        // What stays has the words of the form, which compares them.
        known = target.session.design(target.path).await?;
        let counts = |design: &Design| (design.columns.len(), design.parts.len());
        if counts(&known) != counts(&old.design) {
            return Err(changed());
        }
        (
            bring(rules, table, &new.design, (&old.design, &known), &wanted)?,
            vec![],
        )
    };
    let added = draft.parts.iter().map(|part| &part.now);
    let added = added.filter(|part| !known.parts.contains(part));
    let refers = refers(added, target.path);
    let session = target.session;
    let (_, work) = design::write(
        driver,
        editor,
        session,
        target.path,
        &known,
        &draft,
        wish.create,
    )
    .await?;
    Ok(Aligned {
        draft,
        work,
        left_out,
        refers,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::design::Sorted;

    #[test]
    fn names_follow_the_other_schema() {
        let to = |text: &str| renamed(text, Dialect::default(), "dev", Some("\"prod\""));
        assert_eq!(to("dev.mood"), "\"prod\".mood");
        assert_eq!(to("\"dev\".f(dev, 'dev.x')"), "\"prod\".f(dev, 'dev.x')");
        assert_eq!(to("a.dev.b"), "a.dev.b");
        assert_eq!(
            renamed("ON dev.t (a)", Dialect::default(), "dev", None),
            "ON t (a)"
        );
        assert_eq!(
            to("nextval('dev.t_id_seq'::regclass)"),
            "nextval('\"prod\".t_id_seq'::regclass)"
        );
    }

    #[test]
    fn reads_what_comes_after_the_columns() {
        let of = |sql: &str| options(sql, Dialect::default());
        assert_eq!(of("CREATE TABLE t (a int);\nCREATE INDEX i ON t (a);"), "");
        assert_eq!(
            of("-- (\nCREATE TABLE t (a int) ENGINE = Log;"),
            "ENGINE = Log"
        );
        assert_eq!(of("CREATE UNLOGGED TABLE t (a int);"), "UNLOGGED");
    }

    fn index(name: &str, column: &str) -> Part {
        Part {
            name: name.into(),
            columns: vec![Sorted {
                name: column.into(),
                descending: false,
            }],
            ..Part::new(PartKind::Index)
        }
    }

    #[test]
    fn a_name_that_differs_alone_does_not_count() {
        let editor = Editor {
            columns: true,
            nullable: true,
            automatic: false,
            automatic_later: false,
            create: &[],
            alter: &[],
            unique_index: true,
            descending: true,
            extras: false,
            methods: &[],
            rules: &[],
            types: &[],
        };
        let source = [index("a", "x"), index("b", "y"), index("c", "z")];
        // `c` holds what `a` does on the other side, and `b` changed.
        let target = [index("c", "x"), index("b", "w"), index("e", "v")];
        assert_eq!(pairs(&editor, &source, &target), [(0, 0), (1, 1)]);
    }
}
