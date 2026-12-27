//! Writes the changes of the table tab.
//!
//! Nothing declares the types of a collection: they come from the document to change, or from the
//! columns that the user saw. A field that is not in a row is one that the document does not have.

use bson::{Bson, Document, doc};
use rowdeo_core::{Applied, Cell, Change, Column, Editing, Error, Result, Values};

use crate::{
    client::{Catalog, Client, opened},
    describe::code,
    find, parse,
    value::{MIXED, NUMBER, OTHERS, Row, Table, fits, json, quoted, type_name},
    write::outcome,
};

/// What a cell can hold for good. An object and a list are written as JSON, which says the type of
/// each value, and a number keeps the type that it has.
const TYPES: [&str; 12] = [
    "string", "int", "long", "double", "decimal", "bool", "date", "objectId", "uuid", "object",
    "array", NUMBER,
];

const UNAUTHORIZED: &str = "13";

/// A collection that can be written.
pub struct Place {
    database: String,
    collection: String,
    /// The server only accepts new documents, or to delete many at once.
    is_series: bool,
    /// A list of changes can be all or nothing.
    transactions: bool,
}

impl Place {
    /// `None` for a view, and for what does not exist.
    pub async fn find(client: &mut Client, path: (&str, &str)) -> Result<Option<Self>> {
        let (database, collection) = path;
        let listed = Catalog::Collections(Some(collection));
        let found = client.catalog(database, listed).await?;
        let kind = found.first().and_then(|found| found.get_str("type").ok());
        let is_series = match kind {
            Some("collection") => false,
            Some("timeseries") => true,
            _ => return Ok(None),
        };
        let made = match client.catalog(database, Catalog::Options(collection)).await {
            Ok(made) => made,
            // It takes more rights than to write there. A transaction would then be refused as a
            // whole on a capped collection.
            Err(Error::Server { code, .. }) if code.as_deref() == Some(UNAUTHORIZED) => vec![],
            Err(error) => return Err(error),
        };
        let options = made
            .first()
            .and_then(|made| made.get_document("options").ok());
        let is_capped =
            options.is_some_and(|options| matches!(options.get_bool("capped"), Ok(true)));
        Ok(Some(Self {
            database: database.into(),
            collection: collection.into(),
            is_series,
            transactions: client.transactions && !is_series && !is_capped,
        }))
    }

    pub fn editing(&self) -> Editing {
        Editing {
            insert: true,
            key: match self.is_series {
                true => vec![],
                false => vec!["_id".into()],
            },
            automatic: vec!["_id".into()],
            all_or_nothing: self.transactions,
            types: TYPES.to_vec(),
        }
    }
}

/// What a change does. The user reviews and the server gets the same one.
enum Write {
    Insert(Document),
    Update { found: Document, set: Document },
    Delete { found: Document },
}

impl Write {
    fn new(change: &Change, columns: &[Column], found: Option<Document>) -> Result<Self> {
        Ok(match (change, found) {
            (Change::Insert { values }, _) => Self::Insert(inserted(values, columns)?),
            (Change::Update { values, .. }, Some(found)) => Self::Update {
                set: updated(values, columns, &found)?,
                found,
            },
            (Change::Delete { .. }, Some(found)) => Self::Delete { found },
            (_, None) => return Err(changed()),
        })
    }

    fn text(&self) -> String {
        let id = |found: &Document| {
            let id = found.get("_id").map_or_else(|| "null".into(), code);
            format!("{{ _id: {id} }}")
        };
        match self {
            Self::Insert(document) => format!("insertOne({})", spaced(document)),
            Self::Update { found, set } => {
                format!("updateOne({}, {{ $set: {} }})", id(found), spaced(set))
            }
            Self::Delete { found } => format!("deleteOne({})", id(found)),
        }
    }

    fn command(self, collection: &str) -> Document {
        match self {
            Self::Insert(document) => doc! { "insert": collection, "documents": [document] },
            Self::Update { found, set } => doc! { "update": collection, "updates": [{
                "q": same(found),
                "u": { "$set": set },
                "multi": false,
                "collation": simple(),
            }] },
            Self::Delete { found } => doc! { "delete": collection, "deletes": [{
                "q": same(found),
                "limit": 1,
                "collation": simple(),
            }] },
        }
    }
}

/// Only this very document: nobody can change it between the moment it is read and the write.
fn same(found: Document) -> Document {
    let id = found.get("_id").cloned().unwrap_or(Bson::Null);
    doc! {
        "_id": { "$eq": id },
        "$expr": { "$eq": ["$$ROOT", { "$literal": found }] },
    }
}

/// A collection may say that `a` and `A` are the same.
// ponytail: where it does, the index on `_id` does not help and each change reads the collection.
fn simple() -> Document {
    doc! { "locale": "simple" }
}

pub fn spaced(document: &Document) -> String {
    let fields = document
        .iter()
        .map(|(name, value)| format!("{}: {}", find::key(name), code(value)));
    match document.is_empty() {
        true => "{}".into(),
        false => format!("{{ {} }}", fields.collect::<Vec<_>>().join(", ")),
    }
}

fn inserted(values: &Values, columns: &[Column]) -> Result<Document> {
    let mut document = Document::new();
    for (name, cell) in values {
        let value = match cell {
            None => Bson::Null,
            Some(text) => {
                typed(type_of(name, columns)?, text).map_err(|error| in_field(error, name))?
            }
        };
        match value {
            // From a copied row.
            Bson::Document(others) if name == OTHERS => document.extend(others),
            Bson::Null if name == OTHERS => {}
            value => {
                document.insert(name, value);
            }
        }
    }
    Ok(document)
}

fn updated(values: &Values, columns: &[Column], found: &Document) -> Result<Document> {
    let mut set = Document::new();
    for (name, cell) in values {
        let value = changed_to(name, cell, type_of(name, columns)?, found);
        set.insert(name, value.map_err(|error| in_field(error, name))?);
    }
    if set.is_empty() {
        return Err(Error::Unsupported("nothing to change".into()));
    }
    Ok(set)
}

fn changed_to(name: &str, cell: &Cell, column: &str, found: &Document) -> Result<Bson> {
    let refuse = |why: &str| Err(Error::Unsupported(why.into()));
    if name == "_id" {
        return refuse("it never changes. Add a document with the new one, then delete this one");
    }
    if name == OTHERS || !find::is_plain(name) {
        return refuse("it cannot be changed from the grid. Use replaceOne in a MongoDB file");
    }
    if !TYPES.contains(&column) {
        return refuse(&format!(
            "a column of type {column} cannot be changed from the grid. Use updateOne in a MongoDB file"
        ));
    }
    let before = found.get(name).filter(|value| **value != Bson::Null);
    let type_name = match before {
        None => column,
        // The grid shows it with the other fields.
        Some(value) if !fits(value, column) => {
            return refuse(&format!(
                "this document has a value of type {}",
                type_name(value)
            ));
        }
        Some(value) => type_name(value),
    };
    let Some(text) = cell else {
        return Ok(Bson::Null);
    };
    // The rest of an object must come back as it was.
    if let Some(value @ (Bson::Document(_) | Bson::Array(_))) = before
        && !parse::value(&json(value)).is_ok_and(|again| is_same(&again, value))
    {
        return refuse("it holds something that Rowdeo cannot write back exactly");
    }
    typed(type_name, text)
}

/// To the last bit: 1 is not 1.0, and NaN is NaN.
fn is_same(one: &Bson, other: &Bson) -> bool {
    let bytes = |value: &Bson| doc! { "": value.clone() }.to_vec().ok();
    bytes(one).is_some() && bytes(one) == bytes(other)
}

fn type_of<'a>(name: &str, columns: &'a [Column]) -> Result<&'a str> {
    let found = columns.iter().find(|column| column.name == name);
    found.map(|column| &*column.type_name).ok_or_else(|| {
        Error::Unsupported(format!("the grid has no \"{name}\": refresh and try again"))
    })
}

/// The value of a text of the grid, of this very type.
pub fn typed(type_name: &str, text: &str) -> Result<Bson> {
    let refuse = |why: &str| Err(Error::Unsupported(why.into()));
    let trimmed = text.trim();
    match type_name {
        "string" => Ok(text.into()),
        "bool" => match trimmed {
            "true" => Ok(true.into()),
            "false" => Ok(false.into()),
            _ => refuse("write true or false"),
        },
        "int" => match trimmed.parse::<i32>() {
            Ok(number) => Ok(number.into()),
            Err(_) => refuse("this does not fit in an int"),
        },
        "long" => match trimmed.parse::<i64>() {
            Ok(number) => Ok(number.into()),
            Err(_) => refuse("this does not fit in a long"),
        },
        "double" => match trimmed.parse::<f64>() {
            // `1e999` is read as an infinity.
            Ok(number) if number.is_finite() || !trimmed.contains(|c: char| c.is_ascii_digit()) => {
                Ok(number.into())
            }
            _ => refuse("this is not a double"),
        },
        "decimal" => parse::build("NumberDecimal", trimmed),
        "objectId" => parse::build("ObjectId", trimmed),
        "uuid" => parse::build("UUID", trimmed),
        // The grid writes the dates that no calendar has as JSON.
        "date" => match parse::value(text) {
            Ok(date @ Bson::DateTime(_)) => Ok(date),
            _ => parse::build("ISODate", trimmed),
        },
        NUMBER => refuse(
            "this column holds several types of numbers, and nothing says which one to write. Use a MongoDB file",
        ),
        MIXED => parse::value(text),
        // Binary values and the like, from a copied row, or an object.
        expected => match parse::value(text)? {
            value if self::type_name(&value) == expected => Ok(value),
            value => refuse(&format!(
                "this is of type {}, not {expected}",
                self::type_name(&value)
            )),
        },
    }
}

pub fn in_field(error: Error, name: &str) -> Error {
    let place = |message| format!("Field {}: {message}", quoted(name));
    match error {
        Error::Unsupported(message) => Error::Unsupported(place(message)),
        Error::Server { message, .. } => Error::Unsupported(place(message)),
        other => other,
    }
}

fn changed() -> Error {
    Error::Unsupported(
        "This document was changed or deleted since it was loaded, and was not written over: refresh to see it as it is now.".into(),
    )
}

/// The document shown as `row`, if it is still exactly the same.
// ponytail: a number whose type alone changed looks the same in the grid, which may show an int and
// a long in one column. What is written has the type that the document has now.
async fn find(
    client: &mut Client,
    place: &Place,
    columns: &[Column],
    row: &Values,
    within: Option<&mut Transaction>,
) -> Result<Option<Document>> {
    if place.is_series {
        return Err(Error::Unsupported(
            "a time series only accepts new documents".into(),
        ));
    }
    let Some((_, id)) = row.iter().find(|(name, _)| name == "_id") else {
        return Err(Error::Unsupported(
            "without its _id, a document cannot be told from the others".into(),
        ));
    };
    let ids = match id {
        None => vec![Bson::Null],
        Some(text) => match type_of("_id", columns)? {
            // Equal numbers are the same `_id`, whatever their types.
            NUMBER => ["double", "decimal"]
                .iter()
                .filter_map(|name| typed(name, text).ok())
                .collect(),
            name => vec![typed(name, text)?],
        },
    };
    let mut command = doc! { "find": &place.collection, "filter": { "_id": { "$in": ids } } };
    if let Some(transaction) = within {
        transaction.join(&mut command);
    }
    let (mut cursor, mut found) = opened(client.run(&place.database, command).await?)?;
    while cursor.id != 0 {
        found.extend(client.more(&mut cursor, 1000).await?);
    }
    let table = Table::of(columns);
    found.retain(|document| {
        let shown = table.row(document.clone());
        shown.is_whole && values(columns, shown) == *row
    });
    Ok(match found.len() {
        1 => found.pop(),
        _ => None,
    })
}

/// As the page sends a row: without the fields that are not there.
fn values(columns: &[Column], row: Row) -> Values {
    let Row { cells, missing, .. } = row;
    let all = columns.iter().zip(cells).enumerate();
    let there = all.filter(|(index, _)| !missing.contains(index));
    there
        .map(|(_, (column, cell))| (column.name.clone(), cell))
        .collect()
}

fn row_of(change: &Change) -> Option<&Values> {
    match change {
        Change::Insert { .. } => None,
        Change::Update { row, .. } | Change::Delete { row } => Some(row),
    }
}

pub async fn preview(
    client: &mut Client,
    place: &Place,
    columns: &[Column],
    changes: &[Change],
) -> Result<String> {
    let mut script = String::new();
    if changes.len() > 1 {
        script.push_str(match place.transactions {
            true => "// In one transaction: all of these changes, or none.\n",
            false => "// Not all or nothing here: after an error, the changes before it stay.\n",
        });
    }
    if changes.iter().any(|change| row_of(change).is_some()) {
        script.push_str("// Each document must still be as you loaded it, or it is left alone.\n");
    }
    let name = format!(
        "db.getSiblingDB({}).getCollection({})",
        quoted(&place.database),
        quoted(&place.collection)
    );
    for (index, change) in changes.iter().enumerate() {
        let write = async {
            let found = match row_of(change) {
                Some(row) => find(client, place, columns, row, None).await?,
                None => None,
            };
            Write::new(change, columns, found)
        };
        let write = write
            .await
            .map_err(|error| error.of_change(index, changes))?;
        script.push_str(&format!("{name}.{};\n", write.text()));
    }
    Ok(script)
}

/// Several commands that the server keeps or forgets together.
struct Transaction {
    session: Document,
    is_started: bool,
}

impl Transaction {
    fn new() -> Self {
        Self {
            session: doc! { "id": bson::Uuid::new() },
            is_started: false,
        }
    }

    fn join(&mut self, command: &mut Document) {
        command.extend(doc! {
            "lsid": self.session.clone(),
            "txnNumber": 1_i64,
            "autocommit": false,
        });
        if !self.is_started {
            command.insert("startTransaction", true);
            self.is_started = true;
        }
    }

    async fn end(mut self, client: &mut Client, how: &str) -> Result<Document> {
        let mut command = doc! { how: 1 };
        self.join(&mut command);
        client.run("admin", command).await
    }
}

/// In order. All of them or none where the server can, and otherwise up to the first error.
pub async fn apply(
    client: &mut Client,
    place: &Place,
    columns: &[Column],
    changes: &[Change],
) -> Result<Applied> {
    // One change is always whole.
    let is_whole = place.transactions && changes.len() > 1;
    let mut transaction = is_whole.then(Transaction::new);
    for (index, change) in changes.iter().enumerate() {
        let done = apply_one(client, place, columns, change, transaction.as_mut()).await;
        let (error, count) = match done {
            Ok(None) => continue,
            // Written, though the server is not sure to keep it.
            Ok(Some(error)) => (error, index + 1),
            Err(error) => (error.of_change(index, changes), index),
        };
        if let Some(transaction) = transaction {
            // Closing the connection does it too, but a server may take a while to notice.
            transaction.end(client, "abortTransaction").await.ok();
            return Err(error);
        }
        let error = match error {
            Error::Connection(_) if changes.len() == 1 => return Err(lost(error)),
            Error::Connection(_) => lost(error),
            other => other,
        };
        if count == 0 {
            return Err(error);
        }
        return Ok(Applied {
            count,
            error: Some(error.and(&report(&changes[..count], changes.len() - count))),
        });
    }
    let mut error = None;
    if let Some(transaction) = transaction {
        let answer = transaction.end(client, "commitTransaction").await;
        let answer = answer.map_err(|error| match error {
            Error::Connection(_) => lost(error),
            other => other,
        })?;
        error = outcome(&answer).error;
    }
    Ok(Applied {
        count: changes.len(),
        error,
    })
}

fn lost(error: Error) -> Error {
    error.and("The connection was lost while saving: refresh to see what was written.")
}

/// What stays after an error, where nothing undoes it.
fn report(written: &[Change], left: usize) -> String {
    let count = |is: fn(&Change) -> bool| written.iter().filter(|change| is(change)).count();
    let parts = [
        (count(|c| matches!(c, Change::Delete { .. })), "deleted"),
        (count(|c| matches!(c, Change::Update { .. })), "changed"),
        (count(|c| matches!(c, Change::Insert { .. })), "added"),
    ];
    let parts = parts.iter().filter(|(count, _)| *count > 0);
    let parts: Vec<_> = parts.map(|(n, what)| format!("{n} {what}")).collect();
    format!(
        "Already written, and not undone: {}. Not written: {left}.",
        parts.join(", ")
    )
}

/// The error that comes with a change that is written all the same.
async fn apply_one(
    client: &mut Client,
    place: &Place,
    columns: &[Column],
    change: &Change,
    mut within: Option<&mut Transaction>,
) -> Result<Option<Error>> {
    let found = match row_of(change) {
        Some(row) => find(client, place, columns, row, within.as_deref_mut()).await?,
        None => None,
    };
    let mut command = Write::new(change, columns, found)?.command(&place.collection);
    if let Some(transaction) = within {
        transaction.join(&mut command);
    }
    let answer = client.run(&place.database, command).await?;
    let outcome = outcome(&answer);
    if !outcome.is_written {
        return Err(outcome.error.unwrap_or_else(changed));
    }
    // The documents it matched, even those that already had the new value.
    match crate::client::number_of(answer.get("n")) {
        Some(1) => Ok(outcome.error),
        _ => Err(changed()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn columns(columns: &[(&str, &str)]) -> Vec<Column> {
        let columns = columns.iter().map(|(name, type_name)| Column {
            name: (*name).into(),
            type_name: (*type_name).into(),
        });
        columns.collect()
    }

    #[test]
    fn keeps_the_type_of_each_value() {
        for (type_name, text, value) in [
            ("string", "7", Bson::String("7".into())),
            ("string", "", Bson::String(String::new())),
            ("string", " null ", Bson::String(" null ".into())),
            ("int", "7", Bson::Int32(7)),
            ("long", "7", Bson::Int64(7)),
            ("double", "7", Bson::Double(7.0)),
            ("double", "-Infinity", Bson::Double(f64::NEG_INFINITY)),
            ("bool", "false", Bson::Boolean(false)),
            ("array", "[7,7.0]", Bson::Array(vec![7.into(), 7.0.into()])),
            ("mixed", "\"7\"", Bson::String("7".into())),
        ] {
            assert_eq!(typed(type_name, text).unwrap(), value, "{type_name} {text}");
        }
        for text in ["1.10", "1E+3", "9.999999999999999999999999999999999E+6144"] {
            assert_eq!(typed("decimal", text).unwrap().to_string(), text);
        }
        for (type_name, text) in [
            ("int", "7.0"),
            ("int", "3000000000"),
            ("int", ""),
            ("long", "9223372036854775808"),
            ("double", "1e999"),
            ("double", "seven"),
            ("decimal", "1.2345678901234567890123456789012345678"),
            ("bool", "yes"),
            ("date", "soon"),
            ("objectId", "7"),
            ("uuid", "7"),
            ("object", "[1]"),
            ("array", "{a:1}"),
            ("number", "7"),
        ] {
            assert!(typed(type_name, text).is_err(), "{type_name} {text}");
        }
    }

    #[test]
    fn writes_the_type_that_the_document_has() {
        let columns = columns(&[
            ("_id", "int"),
            ("n", "number"),
            ("s", "string"),
            ("m", MIXED),
            ("a.b", "int"),
            (OTHERS, "object"),
        ]);
        let found = doc! { "_id": 1, "n": 5_i64, "m": 1, "late": 1 };
        let set = |name: &str, cell: Option<&str>| {
            let values = vec![(name.to_owned(), cell.map(Into::into))];
            updated(&values, &columns, &found)
        };
        assert_eq!(set("n", Some("6")).unwrap(), doc! { "n": 6_i64 });
        assert_eq!(set("n", None).unwrap(), doc! { "n": null });
        // The field was not there: its column says the type.
        assert_eq!(set("s", Some("")).unwrap(), doc! { "s": "" });
        for (name, cell) in [
            ("n", Some("6.5")),
            ("_id", Some("2")),
            ("m", Some("2")),
            ("m", None),
            ("a.b", Some("2")),
            (OTHERS, Some("{}")),
            ("nowhere", Some("2")),
        ] {
            assert!(set(name, cell).is_err(), "{name}");
        }
        let odd = doc! { "_id": 1, "s": 7 };
        let values = vec![("s".to_owned(), Some("x".to_owned()))];
        assert!(updated(&values, &columns, &odd).is_err());
        let nothing = doc! { "_id": 1, "n": null };
        let values = vec![("n".to_owned(), Some("7".to_owned()))];
        assert!(updated(&values, &columns, &nothing).is_err());
    }

    #[test]
    fn a_copied_row_gives_the_same_document() {
        let document = doc! {
            "s": "", "n": null, "l": 5_i64, "o": { "a": [1, 2.0, 3_i64] },
            "b": bson::Binary { subtype: bson::spec::BinarySubtype::Generic, bytes: vec![0, 255] },
            "t": bson::Timestamp { time: 5, increment: 6 },
        };
        let mut table = Table::new(std::slice::from_ref(&document), true);
        let mut copied = document.clone();
        copied.insert("late", "x");
        let row = values(&table.columns, table.row(copied.clone()));
        assert_eq!(inserted(&row, &table.columns).unwrap(), copied);
        table = Table::of(&table.columns);
        let row = values(&table.columns, table.row(doc! { "s": "a" }));
        assert_eq!(row, [("s".to_owned(), Some("a".to_owned()))]);
    }
}
