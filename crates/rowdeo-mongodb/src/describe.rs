//! What the server knows of a collection: the statements that make it, and what its fields and
//! those of the others say of their links.

use bson::{Bson, Document, doc};
use rowdeo_core::{
    Error, Result,
    diagram::{self, Field, Overview},
    relations::Identifier,
};

use crate::{
    client::{Catalog, Client, opened},
    find::is_plain,
    value::{kind, quoted, shell},
};

/// Documents read in each collection to guess the links. The server only sends names and types.
const SAMPLE: i32 = 20;
/// Collections read by one command.
const AT_ONCE: usize = 50;
const PATIENCE_MS: i32 = 5000;

/// The fields that may identify a document, here or elsewhere.
pub async fn identifiers(
    client: &mut Client,
    database: &str,
    collections: &[&str],
) -> Result<Vec<Identifier>> {
    let wanted = doc! { "$or": [
        { "$regexMatch": { "input": "$$this.k", "regex": "id$", "options": "i" } },
        { "$eq": [{ "$type": "$$this.v" }, "objectId"] },
    ] };
    let (rows, _) = fields(client, database, collections, &wanted.into()).await?;
    Ok(rows.iter().filter_map(identifier).collect())
}

/// Every field of the first documents of each collection, in their order.
pub async fn overview(
    client: &mut Client,
    database: &str,
    collections: &[&str],
) -> Result<Overview> {
    let (rows, unread) = fields(client, database, collections, &true.into()).await?;
    // An empty collection, or one that cannot be read, is there all the same.
    let mut found: Vec<_> = collections
        .iter()
        .map(|name| ((*name).to_owned(), vec![Field::default()]))
        .collect();
    for row in &rows {
        let Ok(name) = row.get_str("collection") else {
            continue;
        };
        let types = row.get_array("types").into_iter().flatten();
        let mut types: Vec<_> = types.filter_map(Bson::as_str).collect();
        types.sort_unstable();
        if types.len() > 1 {
            types.retain(|name| *name != "null");
        }
        let field = Field {
            name: row.get_str("_id").unwrap_or_default().into(),
            type_name: types.join(" or "),
            key: matches!(row.get_str("_id"), Ok("_id")),
        };
        if let Some((_, fields)) = found.iter_mut().find(|(own, _)| own == name) {
            fields.push(field);
        }
    }
    let drawn = found
        .into_iter()
        .flat_map(|(name, fields)| fields.into_iter().map(move |field| (name.clone(), field)));
    Ok(Overview {
        tables: diagram::tables(&[database.to_owned()], drawn),
        keys: vec![],
        identifiers: Some(rows.iter().filter_map(identifier).collect()),
        sampled: true,
        unread,
    })
}

/// The fields that `wanted` keeps, with the types each one has. Then the collections that could not
/// be read.
async fn fields(
    client: &mut Client,
    database: &str,
    collections: &[&str],
    wanted: &Bson,
) -> Result<(Vec<Document>, Vec<String>)> {
    let mut found = vec![];
    let mut unread = vec![];
    for some in collections.chunks(AT_ONCE) {
        let mut pipeline = names(some[0], wanted);
        let others = some[1..].iter();
        pipeline.extend(others.map(|name| {
            doc! { "$unionWith": { "coll": *name, "pipeline": names(name, wanted) } }.into()
        }));
        let command = doc! {
            "aggregate": some[0],
            "pipeline": pipeline,
            "cursor": { "batchSize": 10_000 },
            "maxTimeMS": PATIENCE_MS,
        };
        let (mut cursor, mut rows) = match client.run(database, command).await {
            Ok(answer) => opened(answer)?,
            // Too slow, or a collection that cannot be read: there is less to guess from.
            Err(Error::Server { .. }) => {
                // ponytail: loses the others of this command, ask one by one if it happens in practice.
                unread.extend(some.iter().map(ToString::to_string));
                continue;
            }
            Err(error) => return Err(error),
        };
        while cursor.id != 0 {
            rows.extend(client.more(&mut cursor, 10_000).await?);
        }
        found.extend(rows);
    }
    Ok((found, unread))
}

/// For each field, the types it has.
fn names(collection: &str, wanted: &Bson) -> Vec<Bson> {
    let fields =
        doc! { "$filter": { "input": { "$objectToArray": "$$ROOT" }, "cond": wanted.clone() } };
    let types = doc! { "$map": {
        "input": fields,
        "in": { "k": "$$this.k", "t": { "$type": "$$this.v" } },
    } };
    let stages = [
        doc! { "$limit": SAMPLE },
        doc! { "$project": { "_id": 0, "field": types } },
        doc! { "$unwind": { "path": "$field", "includeArrayIndex": "at" } },
        doc! { "$group": {
            "_id": "$field.k",
            "types": { "$addToSet": "$field.t" },
            "at": { "$min": "$at" },
        } },
        doc! { "$sort": { "at": 1, "_id": 1 } },
        doc! { "$set": { "collection": { "$literal": collection } } },
    ];
    stages.map(Bson::from).into()
}

/// `None` when its values do not all have the same type: nothing can be said of them.
fn identifier(row: &Document) -> Option<Identifier> {
    let types = row.get_array("types").ok()?.iter();
    let types = types
        .filter_map(Bson::as_str)
        .filter(|name| *name != "null");
    let mut types: Vec<_> = types
        .map(|name| match kind(name).is_number() {
            // The same number can be an int, a long or a double.
            true => "int",
            false => name,
        })
        .collect();
    types.dedup();
    let [type_name @ ("int" | "string" | "objectId" | "binData")] = types[..] else {
        return None;
    };
    let column = row.get_str("_id").ok().filter(|name| is_plain(name))?;
    Some(Identifier {
        table: row.get_str("collection").ok()?.into(),
        column: column.into(),
        type_name: type_name.into(),
    })
}

/// Statements for the MongoDB shell. `None` when there is no such collection.
pub async fn definition(
    client: &mut Client,
    database: &str,
    collection: &str,
) -> Result<Option<String>> {
    let found = client
        .catalog(database, Catalog::Options(collection))
        .await?;
    let Some(found) = found.first() else {
        return Ok(None);
    };
    let mut options = found.get_document("options").cloned().unwrap_or_default();
    let name = quoted(collection);
    if matches!(found.get_str("type"), Ok("view")) {
        let source = options.remove("viewOn").unwrap_or(Bson::Null);
        let pipeline = options.remove("pipeline").unwrap_or(Bson::Array(vec![]));
        let more = and_options(options);
        return Ok(Some(format!(
            "db.createView({name}, {}, {}{more})\n",
            code(&source),
            laid(&pipeline, 0)
        )));
    }
    let mut text = format!("db.createCollection({name}{})\n", and_options(options));
    for mut index in client
        .catalog(database, Catalog::Indexes(collection))
        .await?
    {
        // The server always makes this one, and chooses the version of the others.
        if matches!(index.get_str("name"), Ok("_id_")) {
            continue;
        }
        index.remove("v");
        let key = index.remove("key").unwrap_or(Bson::Null);
        text.push_str(&format!(
            "db.getCollection({name}).createIndex({}{})\n",
            code(&key),
            and_options(index)
        ));
    }
    Ok(Some(text))
}

fn and_options(options: Document) -> String {
    match options.is_empty() {
        true => String::new(),
        false => format!(", {}", laid(&options.into(), 0)),
    }
}

/// What the shell reads as this very value. It takes extended JSON for ordinary objects.
pub fn code(value: &Bson) -> String {
    match value {
        Bson::Document(document) => {
            let fields = document
                .iter()
                .map(|(name, value)| format!("{}:{}", quoted(name), code(value)));
            format!("{{{}}}", fields.collect::<Vec<_>>().join(","))
        }
        Bson::Array(values) => {
            let values: Vec<_> = values.iter().map(code).collect();
            format!("[{}]", values.join(","))
        }
        Bson::RegularExpression(regex) => format!(
            "RegExp({}, {})",
            quoted(regex.pattern.as_str()),
            quoted(regex.options.as_str())
        ),
        Bson::Timestamp(at) => format!("Timestamp({}, {})", at.time, at.increment),
        Bson::Binary(binary) if binary.subtype != bson::spec::BinarySubtype::Uuid => format!(
            "BinData({}, \"{}\")",
            u8::from(binary.subtype),
            base64::Engine::encode(&base64::engine::general_purpose::STANDARD, &binary.bytes)
        ),
        Bson::MinKey => "MinKey()".into(),
        Bson::MaxKey => "MaxKey()".into(),
        Bson::Double(number) if !number.is_finite() => {
            format!("{number}").replace("inf", "Infinity")
        }
        // ponytail: a date before year 0 or after 9999, and code with a scope, stay extended JSON.
        _ => shell(value),
    }
}

/// On several lines when it is long.
fn laid(value: &Bson, depth: usize) -> String {
    let short = code(value);
    if short.len() + depth * 2 <= 80 {
        return short;
    }
    let inside = "  ".repeat(depth + 1);
    let (ends, parts): (_, Vec<_>) = match value {
        Bson::Document(document) => {
            let parts = document.iter().map(|(name, value)| {
                format!("{inside}{}: {}", quoted(name), laid(value, depth + 1))
            });
            (["{", "}"], parts.collect())
        }
        Bson::Array(values) => {
            let parts = values
                .iter()
                .map(|value| format!("{inside}{}", laid(value, depth + 1)));
            (["[", "]"], parts.collect())
        }
        _ => return short,
    };
    let [start, end] = ends;
    format!(
        "{start}\n{}\n{}{end}",
        parts.join(",\n"),
        "  ".repeat(depth)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_the_fields_that_have_one_type() {
        let row = |types: &[&str]| doc! { "_id": "userId", "types": types, "collection": "a" };
        let type_of = |types: &[&str]| identifier(&row(types)).map(|found| found.type_name);
        assert_eq!(type_of(&["long", "null", "double"]).as_deref(), Some("int"));
        assert_eq!(type_of(&["objectId"]).as_deref(), Some("objectId"));
        for types in [&["int", "string"][..], &["array"], &["null"], &[]] {
            assert_eq!(type_of(types), None);
        }
    }

    #[test]
    fn writes_what_reads_the_same() {
        let text = r#"{ a: [NumberLong("7"), 7, 7.0, NumberDecimal("1.10"), null, true, "x\"y"],
            "b.c": { d: ISODate("2025-01-01"), e: ObjectId("65a000000000000000000001") },
            f: /a"b\/c/i, g: BinData(0, "AAE="), h: Timestamp(5, 6), i: MinKey(), j: MaxKey(),
            k: UUID("00112233-4455-6677-8899-aabbccddeeff") }"#;
        let value = crate::parse::value(text).unwrap();
        let written = code(&value);
        assert_eq!(crate::parse::value(&written).unwrap(), value, "{written}");
        assert!(!written.contains("\"$"), "{written}");
        assert_eq!(code(&Bson::Double(f64::NEG_INFINITY)), "-Infinity");
    }

    #[test]
    fn lays_out_what_is_long() {
        let short = doc! { "a": [1, { "b": 2.0 }] };
        assert_eq!(laid(&short.into(), 0), r#"{"a":[1,{"b":2.0}]}"#);
        let text = "x".repeat(75);
        let long = doc! { "a": [&text, { "b": 1 }] };
        assert_eq!(
            laid(&long.into(), 0),
            format!("{{\n  \"a\": [\n    \"{text}\",\n    {{\"b\":1}}\n  ]\n}}")
        );
    }
}
