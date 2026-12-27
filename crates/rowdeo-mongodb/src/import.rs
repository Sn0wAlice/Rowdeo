//! Writes the rows of a file or of another table as documents.
//!
//! A transaction is limited in size and time, so nothing here is one. A new collection is filled
//! under a name that nobody knows, then renamed, which the server refuses when the name is taken:
//! what a failed import removes can only be its own. In a collection that exists, the documents
//! before an error stay, and are counted.

use std::{collections::HashSet, sync::Arc};

use bson::{Binary, Bson, Document, doc, spec::BinarySubtype};
use rowdeo_core::{
    Cell, Column, Error, Import, ImportPlan, ImportTable, Language, Left, Result, Shape, Target,
    async_trait,
};

use crate::{
    client::{Catalog, Client, number_of},
    connect::Connector,
    edit::{in_field, spaced, typed},
    find::is_plain,
    value::{MIXED, NUMBER, OTHERS, json, quoted},
    write::outcome,
};

/// The digits of a decimal.
const DIGITS: u32 = 34;
/// Documents in one command. The server has the last word on their size.
const DOCUMENTS: usize = 1000;
const BYTES: usize = 8 << 20;
const LONGEST: usize = 16 << 20;
/// Of a database, a dot and a collection.
const LONGEST_NAME: usize = 255;
/// A date that loses what is under the millisecond, since the user said so.
pub const CUT: &str = "date(ms)";
/// What the user can write as the type of a field. The last ones come from another collection.
const TYPES: [&str; 20] = [
    "string",
    "int",
    "long",
    "double",
    "decimal",
    "bool",
    "date",
    CUT,
    "objectId",
    "uuid",
    "binData",
    "object",
    "array",
    MIXED,
    "timestamp",
    "regex",
    "javascript",
    "symbol",
    "minKey",
    "maxKey",
];

const NOT_FOUND: &str = "26";
const NAME_TAKEN: &str = "48";
const OTHER_COLLECTION: &str = "361";
const DUPLICATE: &str = "11000";
const UNAUTHORIZED: &str = "13";

pub fn column_type(shape: Shape) -> String {
    match shape {
        Shape::Integer => "long",
        Shape::Decimal(digits, _) if digits <= DIGITS => "decimal",
        Shape::Number(_) => "decimal",
        // A text keeps all the digits.
        Shape::Decimal(..) | Shape::Text => "string",
        Shape::Float => "double",
        Shape::Boolean => "bool",
        Shape::Bytes => "binData",
        Shape::Date | Shape::Timestamp | Shape::Instant => "date",
    }
    .into()
}

/// Between two collections a type stays, unless the grid does not say which one each value has.
pub fn same_type(source: Language, type_name: &str) -> Option<String> {
    let is_known = type_name != NUMBER && TYPES.contains(&type_name);
    (matches!(source, Language::Mongodb) && is_known).then(|| type_name.into())
}

pub fn bytes(bytes: &[u8]) -> String {
    json(&Bson::Binary(Binary {
        subtype: BinarySubtype::Generic,
        bytes: bytes.to_vec(),
    }))
}

pub struct MongoImport {
    client: Client,
    connector: Arc<Connector>,
    database: String,
    /// What the user calls it.
    name: String,
    /// The name of a new collection until it has all its documents.
    draft: Option<String>,
    /// What the server knows it by, whatever its name. Not for a time series.
    uuid: Option<Bson>,
    columns: Vec<Column>,
    /// The cells of the next rows that are no field at all.
    left_out: HashSet<(usize, usize)>,
    /// The draft was asked for, and is not renamed.
    unfinished: bool,
    left: Left,
}

impl MongoImport {
    pub async fn new(
        mut client: Client,
        connector: Arc<Connector>,
        table: &ImportTable,
        (database, name): (&str, &str),
    ) -> Result<(Self, ImportPlan)> {
        let refuse = |why: String| Err(Error::Unsupported(why));
        check(&table.columns)?;
        let listed = Catalog::Collections(Some(name));
        let found = client.catalog(database, listed).await?;
        let kind = found.first().and_then(|found| found.get_str("type").ok());
        let mut uuid = None;
        match (table.create, kind) {
            (true, None) => check_name(database, name)?,
            (true, Some(_)) => {
                return refuse(format!(
                    "{} already exists: choose another name",
                    quoted(name)
                ));
            }
            (false, None) => return refuse(format!("{} does not exist any more", quoted(name))),
            (false, Some("view")) => {
                return refuse("a view only shows documents: import into its collection".into());
            }
            (false, Some(kind)) => {
                // It takes more rights than to write there.
                let made = client.catalog(database, Catalog::Options(name)).await;
                let made = made.unwrap_or_default();
                let made = made.first();
                let options = made.and_then(|made| made.get_document("options").ok());
                if options.is_some_and(|options| matches!(options.get_bool("capped"), Ok(true))) {
                    return refuse(
                        "this collection is capped: it would delete its oldest documents to make room for these"
                            .into(),
                    );
                }
                if kind != "timeseries" {
                    uuid = made.and_then(uuid_of);
                }
            }
        }
        let draft = format!(
            "rowdeo_import_{}",
            bson::Uuid::new()
                .bytes()
                .map(|b| format!("{b:02x}"))
                .concat()
        );
        let import = Self {
            client,
            connector,
            database: database.into(),
            name: name.into(),
            draft: table.create.then_some(draft),
            uuid,
            columns: table.columns.clone(),
            left_out: HashSet::new(),
            unfinished: false,
            left: Left {
                rows: 0,
                is_exact: true,
            },
        };
        let mut columns = table.columns.clone();
        for column in &mut columns {
            if column.type_name == CUT {
                column.type_name = "date".into();
            }
        }
        let plan = ImportPlan {
            create: None,
            target: Target {
                name: format!("{database}.{name}"),
                ..Target::default()
            },
            columns,
            all_or_nothing: table.create,
        };
        Ok((import, plan))
    }

    fn document(&self, index: usize, row: &[Cell]) -> Result<Document> {
        let mut document = Document::new();
        let mut others = Document::new();
        for (at, (Column { name, type_name }, cell)) in self.columns.iter().zip(row).enumerate() {
            let value = match cell {
                None if self.left_out.contains(&(index, at)) => continue,
                None => Bson::Null,
                Some(text) => value(type_name, text).map_err(|error| in_field(error, name))?,
            };
            match value {
                Bson::Document(fields) if name == OTHERS => others = fields,
                Bson::Null if name == OTHERS => {}
                value => {
                    document.insert(name, value);
                }
            }
        }
        for (name, value) in others {
            if document.contains_key(&name) {
                let twice = format!("{} already has a value", quoted(&name));
                return Err(in_field(Error::Unsupported(twice), OTHERS));
            }
            document.insert(name, value);
        }
        if document.get("_id") == Some(&Bson::Null) {
            return Err(Error::Unsupported(
                "_id is NULL. Leave this column out, and MongoDB gives each document its own"
                    .into(),
            ));
        }
        Ok(document)
    }

    fn documents(&self, rows: &[Vec<Cell>], first: usize) -> Result<Vec<Document>> {
        let rows = rows.iter().enumerate();
        let documents = rows.map(|(index, row)| {
            let document = self.document(index, row);
            document.map_err(|error| error.of_rows(first + index, 1))
        });
        documents.collect()
    }

    /// With the name that the user knows.
    fn named(&self, error: Error) -> Error {
        match (error, &self.draft) {
            (
                Error::Server {
                    code,
                    message,
                    line,
                },
                Some(draft),
            ) => Error::Server {
                code,
                message: message.replace(draft, &self.name),
                line,
            },
            (error, _) => error,
        }
    }

    fn place(&self) -> &str {
        self.draft.as_deref().unwrap_or(&self.name)
    }

    /// Never sent twice: after a lost connection, nobody knows what was written.
    async fn send(&mut self, documents: Vec<Document>, first: usize) -> Result<()> {
        let count = documents.len();
        let mut command = doc! {
            "insert": self.place(),
            "documents": documents,
            // Up to the first error.
            "ordered": true,
        };
        // Otherwise the server makes a collection when it finds none.
        if let Some(uuid) = &self.uuid {
            command.insert("collectionUUID", uuid.clone());
        }
        let answer = match self.client.run(&self.database, command).await {
            Ok(answer) => answer,
            Err(error) => {
                self.left.is_exact = code(&error) == Some(UNAUTHORIZED);
                let rows = error.of_rows(first, count);
                return Err(match rows {
                    Error::Connection(_) if self.draft.is_none() => rows.and(&format!(
                        "The connection was lost while rows {first} to {} were written: some of them may be there. Nothing was sent again.",
                        first + count - 1
                    )),
                    rows => rows,
                });
            }
        };
        let outcome = outcome(&answer);
        if outcome.is_written {
            self.left.rows += count;
            return outcome.error.map_or(Ok(()), Err);
        }
        // `n` is wrong for a time series of MongoDB 7, which counts the refused one.
        let failed = answer.get_array("writeErrors").ok();
        let failed = failed.and_then(|errors| errors.first()?.as_document());
        let index = failed.and_then(|error| number_of(error.get("index")));
        let index = index.and_then(|index| usize::try_from(index).ok());
        let Some(error) = outcome.error else {
            return Ok(());
        };
        let Some(index) = index else {
            self.left.is_exact = false;
            return Err(error.of_rows(first, count));
        };
        self.left.rows += index;
        let error = self.named(error.of_rows(first + index, 1));
        Err(match code(&error) {
            Some(DUPLICATE) if self.draft.is_none() => {
                error.and("The document that is there stays as it is.")
            }
            Some(OTHER_COLLECTION) => {
                error.and("The collection was dropped, renamed or replaced during the import.")
            }
            _ => error,
        })
    }

    /// The collection that has the name that the user chose, if it is the one of this import.
    async fn is_renamed(&self, client: &mut Client) -> Result<bool> {
        let made = Catalog::Options(&self.name);
        let made = client.catalog(&self.database, made).await?;
        let found = made.first().and_then(uuid_of);
        Ok(found.is_some() && found == self.uuid)
    }
}

fn code(error: &Error) -> Option<&str> {
    match error {
        Error::Server { code, .. } => code.as_deref(),
        _ => None,
    }
}

fn uuid_of(made: &Document) -> Option<Bson> {
    made.get_document("info").ok()?.get("uuid").cloned()
}

/// The fields of the documents to write.
fn check(columns: &[Column]) -> Result<()> {
    let refuse = |why: String| Err(Error::Unsupported(why));
    let mut names = HashSet::new();
    for Column { name, type_name } in columns {
        if name.is_empty() {
            return refuse("every field needs a name".into());
        }
        if name != OTHERS && !is_plain(name) {
            return refuse(format!(
                "MongoDB would not find a field named {}: a dot means a field inside another one, and $ an operator. Give it another name",
                quoted(name)
            ));
        }
        if !names.insert(name) {
            return refuse(format!("two fields are named {}", quoted(name)));
        }
        if name == OTHERS && type_name != "object" {
            return refuse(format!("{OTHERS} holds fields: its type is object"));
        }
        if !TYPES.contains(&&**type_name) {
            return refuse(format!(
                "{} is not a type for {}. Choose one of these: {}",
                quoted(type_name),
                quoted(name),
                TYPES.join(", ")
            ));
        }
    }
    Ok(())
}

/// What the server would only refuse at the end, when the draft gets its name.
fn check_name(database: &str, name: &str) -> Result<()> {
    let why = match name {
        _ if name.trim().is_empty() => "a collection needs a name",
        _ if name.contains(['$', '\0']) => "the name of a collection cannot hold $",
        _ if name.starts_with('.') => "the name of a collection cannot start with a dot",
        _ if name.starts_with("system.") => "the names that start with system. are for the server",
        _ if database.len() + 1 + name.len() > LONGEST_NAME => "this name is too long",
        _ => return Ok(()),
    };
    Err(Error::Unsupported(why.into()))
}

fn value(type_name: &str, text: &str) -> Result<Bson> {
    if type_name == "date" && is_finer(text) {
        return Err(Error::Unsupported(format!(
            "a date stops at the millisecond, and {text} goes further. The type {CUT} cuts it, and string keeps it"
        )));
    }
    typed(if type_name == CUT { "date" } else { type_name }, text)
}

/// Than a millisecond.
fn is_finer(text: &str) -> bool {
    let part = text.split_once('.').map_or("", |(_, part)| part);
    let digits = part.chars().take_while(char::is_ascii_digit);
    digits.skip(3).any(|digit| digit != '0')
}

#[async_trait]
impl Import for MongoImport {
    fn leave_out(&mut self, cells: HashSet<(usize, usize)>) {
        self.left_out = cells;
    }

    /// As in the shell, with what becomes of the values that have no place of their own.
    fn review(&self, rows: &[Vec<Cell>]) -> Option<Result<String>> {
        let documents = match self.documents(rows, 1) {
            Ok(documents) => documents,
            Err(error) => return Some(Err(error)),
        };
        let database = format!("db.getSiblingDB({})", quoted(&self.database));
        let name = quoted(&self.name);
        let mut text = String::new();
        if self.draft.is_some() {
            text.push_str(&format!("{database}.createCollection({name});\n"));
        }
        if documents.is_empty() {
            return Some(Ok(text + "// There are no rows to write.\n"));
        }
        let documents: Vec<_> = documents.iter().map(spaced).collect();
        text.push_str(&format!(
            "{database}.getCollection({name}).insertMany([\n    {}\n]);\n",
            documents.join(",\n    ")
        ));
        let has = |is: fn(&Column) -> bool| self.columns.iter().any(is);
        let mut notes = vec!["The other rows are written the same way, in this order."];
        notes.push("NULL is written as null.");
        if !self.left_out.is_empty() {
            notes.push("A field that a source document does not have is left out.");
        }
        if has(|column| ["date", CUT].contains(&&*column.type_name)) {
            notes.push("A date without a time zone is read as UTC.");
        }
        notes.push(match has(|column| column.name == "_id") {
            true => {
                "An _id that is already there, or comes twice, stops the import. No document is replaced."
            }
            false => "MongoDB gives each document its _id.",
        });
        notes.push(match self.draft {
            Some(_) => {
                "The collection has a temporary name until all its documents are there. After an error, it is removed."
            }
            None => "After an error, the documents written before it stay, and Rowdeo counts them.",
        });
        text.extend(notes.iter().map(|note| format!("// {note}\n")));
        Some(Ok(text))
    }

    async fn begin(&mut self) -> Result<()> {
        let Some(draft) = &self.draft else {
            return Ok(());
        };
        self.unfinished = true;
        let create = doc! { "create": draft };
        self.client.run(&self.database, create).await?;
        let made = Catalog::Options(draft);
        let made = self.client.catalog(&self.database, made).await?;
        self.uuid = made.first().and_then(uuid_of);
        match self.uuid {
            Some(_) => Ok(()),
            None => Err(Error::Unsupported(
                "the server does not say which collection it made".into(),
            )),
        }
    }

    async fn write(&mut self, rows: &[Vec<Cell>], first: usize) -> Result<()> {
        let documents = self.documents(rows, first)?;
        self.left_out.clear();
        let (mut some, mut size, mut start) = (vec![], 0, first);
        for (index, document) in documents.into_iter().enumerate() {
            let row = first + index;
            let bytes = document.to_vec().map_or(usize::MAX, |bytes| bytes.len());
            if bytes > LONGEST {
                let long = "a document holds 16 MB at most, and this one is larger";
                // Those before it are ready to go, and the user was told that they stay.
                if !some.is_empty() {
                    self.send(some, start).await?;
                }
                return Err(Error::Unsupported(long.into()).of_rows(row, 1));
            }
            if some.len() >= DOCUMENTS || !some.is_empty() && size + bytes > BYTES {
                self.send(std::mem::take(&mut some), start).await?;
                (size, start) = (0, row);
            }
            size += bytes;
            some.push(document);
        }
        match some.is_empty() {
            true => Ok(()),
            false => self.send(some, start).await,
        }
    }

    async fn commit(&mut self) -> Result<()> {
        let Some(draft) = &self.draft else {
            return Ok(());
        };
        let full = |name: &str| format!("{}.{name}", self.database);
        let rename = doc! { "renameCollection": full(draft), "to": full(&self.name) };
        let renamed = self.client.run("admin", rename).await;
        renamed.map_err(|error| match code(&error) {
            Some(NAME_TAKEN) => {
                error.and("Somebody made it during the import: it was left as it is.")
            }
            _ => error,
        })?;
        self.unfinished = false;
        Ok(())
    }

    async fn undo(&mut self) -> Result<()> {
        let Some(draft) = self.draft.clone().filter(|_| self.unfinished) else {
            return Ok(());
        };
        let undone = async {
            // The connection may be what failed.
            let mut client = self.connector.connect().await?;
            let dropped = client.run(&self.database, doc! { "drop": &draft }).await;
            match dropped {
                Err(error) if code(&error) != Some(NOT_FOUND) => return Err(error),
                _ => {}
            }
            // The server may have renamed it, though its answer was lost.
            self.is_renamed(&mut client).await
        };
        match undone.await {
            Ok(is_renamed) => {
                if !is_renamed {
                    self.left.rows = 0;
                }
                self.left.is_exact = true;
                self.unfinished = false;
                Ok(())
            }
            Err(error) => {
                self.left.is_exact = false;
                Err(error.and(&format!(
                    "It is named {}: drop it when the server answers again.",
                    quoted(&draft)
                )))
            }
        }
    }

    fn left(&self) -> Option<Left> {
        Some(self.left)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn column(name: &str, type_name: &str) -> Column {
        Column {
            name: name.into(),
            type_name: type_name.into(),
        }
    }

    #[test]
    fn keeps_every_digit() {
        for (shape, expected) in [
            (Shape::Integer, "long"),
            (Shape::Decimal(20, 0), "decimal"),
            (Shape::Decimal(39, 0), "string"),
            (Shape::Number(2), "decimal"),
            (Shape::Instant, "date"),
        ] {
            assert_eq!(column_type(shape), expected);
        }
        assert!(value("decimal", &"9".repeat(35)).is_err());
        assert!(value("long", "9223372036854775808").is_err());
        let time = "2024-02-29 01:02:03.123456+00";
        assert!(value("date", time).is_err());
        assert_eq!(
            value(CUT, time).unwrap(),
            value("date", "2024-02-29 01:02:03.123000").unwrap()
        );
    }

    #[test]
    fn refuses_what_would_be_lost() {
        let of = |columns: &[(&str, &str)]| {
            let columns: Vec<_> = columns.iter().map(|(n, t)| column(n, t)).collect();
            check(&columns)
        };
        assert!(
            of(&[
                ("_id", "long"),
                ("A", "string"),
                ("a", CUT),
                (OTHERS, "object")
            ])
            .is_ok()
        );
        for refused in [
            &[("a.b", "int")][..],
            &[("$a", "int")],
            &[("", "int")],
            &[("a", "int"), ("a", "string")],
            &[("a", NUMBER)],
            &[("a", "varchar")],
            &[(OTHERS, "string")],
        ] {
            assert!(of(refused).is_err(), "{refused:?}");
        }
        for name in ["", ".a", "a$b", "system.views", &"x".repeat(251)] {
            assert!(check_name("demo", name).is_err(), "{name}");
        }
        assert!(check_name("demo", "odd \"name\".é").is_ok());
    }
}
