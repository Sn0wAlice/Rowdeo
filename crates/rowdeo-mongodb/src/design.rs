//! Reads the indexes and the validation rule of a collection for the form, and writes the commands
//! that change them. Its fields are declared nowhere.

use bson::{Bson, Document, doc};
use rowdeo_core::{
    Applied, Changes, Design, Editor, Error, Part, PartKind, Result, Work,
    design::{Sorted, with_doubt},
};

use crate::{
    client::{Catalog, Client, number_of},
    describe::code,
    parse,
    value::quoted,
    write::outcome,
};

const CREATE: &str = "db.createCollection(";

const PARTS: &[PartKind] = &[PartKind::Check, PartKind::Index];

pub const EDITOR: Option<Editor> = Some(Editor {
    columns: false,
    nullable: false,
    automatic: false,
    automatic_later: false,
    create: PARTS,
    alter: PARTS,
    unique_index: true,
    descending: true,
    extras: false,
    methods: &[],
    rules: &[],
    types: &[],
});

pub async fn read(client: &mut Client, (database, name): (&str, &str)) -> Result<Design> {
    let found = client.catalog(database, Catalog::Options(name)).await?;
    let found = found
        .first()
        .ok_or_else(|| Error::Unsupported("It is not there any more.".into()))?;
    if !matches!(found.get_str("type"), Ok("collection")) {
        return Err(Error::Unsupported(
            "Rowdeo only changes ordinary collections.".into(),
        ));
    }
    let mut parts = vec![];
    let options = found.get_document("options").ok();
    let rule = options.and_then(|options| options.get_document("validator").ok());
    if let Some(rule) = rule.filter(|rule| !rule.is_empty()) {
        let mut part = Part::new(PartKind::Check);
        part.expression = code(&rule.clone().into());
        parts.push(part);
    }
    for own in client.catalog(database, Catalog::Indexes(name)).await? {
        // The server always has this one, and never drops it.
        if !matches!(own.get_str("name"), Ok("_id_")) {
            parts.push(index(own));
        }
    }
    Ok(Design {
        columns: vec![],
        parts,
    })
}

fn index(mut own: Document) -> Part {
    let mut part = Part::new(PartKind::Index);
    own.remove("v");
    if let Some(Bson::String(name)) = own.remove("name") {
        part.name = name;
    }
    part.unique = matches!(own.remove("unique"), Some(Bson::Boolean(true)));
    let key = own.remove("key");
    let key = key.as_ref().and_then(Bson::as_document);
    let columns = key.into_iter().flatten().map(|(name, order)| {
        let descending = match number_of(Some(order))? {
            1 => false,
            -1 => true,
            _ => return None,
        };
        Some(Sorted {
            name: name.clone(),
            descending,
        })
    });
    match columns.collect::<Option<Vec<_>>>() {
        Some(columns) if own.is_empty() => part.columns = columns,
        // Of text, of places, with an end of life…
        _ => {
            let key = key.map_or_else(String::new, |key| code(&key.clone().into()));
            let more = match own.is_empty() {
                true => String::new(),
                false => format!(", {}", code(&own.into())),
            };
            part.fixed = Some(format!("{key}{more}"));
        }
    }
    part
}

/// Each statement as the user reads it, and the command that it is.
fn commands(collection: &str, changes: &Changes, create: bool) -> Result<Vec<(String, Document)>> {
    let place = format!("db.getCollection({})", quoted(collection));
    let mut rules = changes
        .parts
        .iter()
        .filter(|part| part.kind == PartKind::Check);
    let rule = rules.next();
    if rules.next().is_some() {
        return Err(Error::Unsupported(
            "A collection has one validation rule: join both with $and.".into(),
        ));
    }
    if rule.is_some_and(|rule| !rule.name.is_empty()) {
        return Err(Error::Unsupported(
            "A validation rule has no name in MongoDB.".into(),
        ));
    }
    let rule = rule
        .map(|rule| parse::filter(&rule.expression))
        .transpose()?;
    if rule.as_ref().is_some_and(Document::is_empty) {
        return Err(Error::Unsupported(
            "This rule accepts everything: remove it instead.".into(),
        ));
    }

    let mut commands = vec![];
    if create {
        let mut text = quoted(collection);
        let mut command = doc! { "create": collection };
        if let Some(rule) = rule {
            let options = doc! { "validator": rule };
            text.push_str(&format!(", {}", code(&options.clone().into())));
            command.extend(options);
        }
        commands.push((format!("{CREATE}{text})"), command));
    } else {
        let is_rule = |part: &Part| part.kind == PartKind::Check;
        if rule.is_some() || changes.dropped_parts.iter().any(is_rule) {
            // An empty one accepts everything.
            let command = doc! { "collMod": collection, "validator": rule.unwrap_or_default() };
            let text = format!("db.runCommand({})", code(&command.clone().into()));
            commands.push((text, command));
        }
    }
    let is_index = |part: &&Part| part.kind == PartKind::Index;
    for part in changes.dropped_parts.iter().filter(is_index) {
        commands.push((
            format!("{place}.dropIndex({})", quoted(&part.name)),
            doc! { "dropIndexes": collection, "index": &part.name },
        ));
    }
    for part in changes.parts.iter().filter(is_index) {
        let mut key = Document::new();
        for column in &part.columns {
            key.insert(&column.name, if column.descending { -1 } else { 1 });
        }
        let name = match &*part.name {
            // As the shell names it.
            "" => {
                let names = key.iter().map(|(name, order)| format!("{name}_{order}"));
                names.collect::<Vec<_>>().join("_")
            }
            name => name.to_owned(),
        };
        let mut options = doc! { "name": name };
        if part.unique {
            options.insert("unique", true);
        }
        let text = [&key, &options]
            .map(|own| code(&own.clone().into()))
            .join(", ");
        let mut index = doc! { "key": key };
        index.extend(options);
        commands.push((
            format!("{place}.createIndex({text})"),
            doc! { "createIndexes": collection, "indexes": [index] },
        ));
    }
    Ok(commands)
}

pub fn plan(collection: &str, changes: &Changes, create: bool) -> Result<Work> {
    let commands = commands(collection, changes, create)?;
    let mut work = Work {
        all_or_nothing: commands.len() == 1,
        statements: commands.into_iter().map(|(text, _)| text).collect(),
        ..Work::default()
    };
    if create {
        return Ok(work);
    }
    let has = |parts: &[Part], kind| parts.iter().any(|part| part.kind == kind);
    if has(&changes.parts, PartKind::Check) {
        work.note("The documents that are there are not checked. Those that break the rule may be refused when they change.");
    }
    if has(&changes.parts, PartKind::Index) {
        work.note("The server reads the whole collection to make an index. A unique one fails if two documents have the same values.");
    }
    if has(&changes.dropped_parts, PartKind::Index) {
        work.note("Queries that used a dropped index become slower.");
    }
    Ok(work)
}

pub async fn run(
    client: &mut Client,
    (database, collection): (&str, &str),
    changes: &Changes,
    work: &Work,
) -> Result<Applied> {
    let create = work
        .statements
        .first()
        .is_some_and(|text| text.starts_with(CREATE));
    let commands = commands(collection, changes, create)?;
    let all = commands.len();
    for (count, (_, command)) in commands.into_iter().enumerate() {
        let (done, error) = match client.run(database, command).await {
            Ok(answer) => {
                let outcome = outcome(&answer);
                (usize::from(outcome.is_written), outcome.error)
            }
            Err(error) => (0, Some(with_doubt(error))),
        };
        if error.is_some() {
            let count = count + done;
            return Ok(Applied { count, error });
        }
    }
    Ok(Applied {
        count: all,
        error: None,
    })
}
