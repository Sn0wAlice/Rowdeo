//! The statements that write, and what the server says of them.

use bson::{Bson, Document, doc};
use rowdeo_core::{Effect, Error};

use crate::{
    client::{number_of, refusal},
    command::{self, Answer},
    value::json,
};

pub const NAMES: [&str; 7] = [
    "insertOne",
    "insertMany",
    "updateOne",
    "updateMany",
    "replaceOne",
    "deleteOne",
    "deleteMany",
];

/// The server could not read the statement: it did nothing.
const FAILED_TO_PARSE: &str = "9";
/// It stopped in the middle.
const TIME_EXPIRED: &str = "50";

/// The command of a call, or why it is refused. The server would take `updateOne({}, { a: 1 })`
/// for a new document, and forget the rest of the old one: it does not know the name of the call.
pub fn command(collection: &str, name: &str, arguments: Vec<Bson>) -> Result<Document, String> {
    let mut arguments = arguments.into_iter();
    let first = arguments.next();
    if name.starts_with("insert") {
        let documents = match (name, first) {
            ("insertOne", Some(Bson::Document(document))) => vec![Bson::Document(document)],
            ("insertMany", Some(Bson::Array(all)))
                if !all.is_empty() && all.iter().all(|one| one.as_document().is_some()) =>
            {
                all
            }
            ("insertOne", _) => return Err("it takes one document, such as { a: 1 }".into()),
            _ => return Err("its documents go in a list, such as [{ a: 1 }, { a: 2 }]".into()),
        };
        let mut body = doc! { "insert": collection, "documents": documents };
        options(&mut body, None, arguments, &["ordered"], &[])?;
        return Ok(body);
    }
    let Some(Bson::Document(filter)) = first else {
        return Err("a filter goes first, such as { status: \"paid\" }. For all: {}".into());
    };
    let is_many = name.ends_with("Many");
    if name.starts_with("delete") {
        let mut one = doc! { "q": filter, "limit": i32::from(!is_many) };
        let mut body = doc! { "delete": collection };
        options(
            &mut body,
            Some(&mut one),
            arguments,
            &["let"],
            &["collation", "hint"],
        )?;
        body.insert("deletes", [one]);
        return Ok(body);
    }
    let update = arguments.next();
    let is_operators =
        |update: &Document| !update.is_empty() && update.keys().all(|key| key.starts_with('$'));
    let update = match update {
        Some(Bson::Document(update)) if name == "replaceOne" => {
            if update.keys().any(|key| key.starts_with('$')) {
                return Err("it takes a whole document. updateOne takes operators".into());
            }
            Bson::Document(update)
        }
        Some(Bson::Document(update)) if name != "replaceOne" && is_operators(&update) => {
            Bson::Document(update)
        }
        Some(Bson::Array(stages)) if name != "replaceOne" && !stages.is_empty() => {
            Bson::Array(stages)
        }
        _ if name == "replaceOne" => return Err("the new document goes second".into()),
        _ => {
            return Err(
                "what to change goes second, with operators: { $set: { a: 1 } }. replaceOne takes a whole document"
                    .into(),
            );
        }
    };
    let mut one = doc! { "q": filter, "u": update, "multi": is_many };
    let mut body = doc! { "update": collection };
    let own = match name {
        "updateMany" => &["upsert", "arrayFilters", "collation", "hint"][..],
        "updateOne" => &["upsert", "arrayFilters", "collation", "hint", "sort"],
        _ => &["upsert", "collation", "hint", "sort"],
    };
    options(&mut body, Some(&mut one), arguments, &["let"], own)?;
    body.insert("updates", [one]);
    Ok(body)
}

/// Some go with the command, others with what it changes.
fn options(
    body: &mut Document,
    one: Option<&mut Document>,
    mut arguments: impl Iterator<Item = Bson>,
    of_body: &[&str],
    of_one: &[&str],
) -> Result<(), String> {
    let options = match arguments.next() {
        None | Some(Bson::Null) => Document::new(),
        Some(Bson::Document(options)) => options,
        Some(_) => return Err("its options go in an object".into()),
    };
    if arguments.next().is_some() {
        return Err("it has too many values".into());
    }
    let mut empty = Document::new();
    let one = one.unwrap_or(&mut empty);
    for (option, value) in options {
        if of_one.contains(&&*option) {
            one.insert(option, value);
        } else if of_body.contains(&&*option) || ["comment", "maxTimeMS"].contains(&&*option) {
            body.insert(option, value);
        } else {
            return Err(format!("Rowdeo does not know the option {option}"));
        }
    }
    Ok(())
}

/// What to ask before it runs. The filter `{}` is the missing `WHERE` of MongoDB.
pub fn effect(statement: &str) -> Effect {
    let Ok(command) = command::read(statement) else {
        return Effect::default();
    };
    let body = &command.body;
    let all = |list: &str| {
        let one = body.get_array(list).ok().and_then(|all| all.first());
        let one = one.and_then(Bson::as_document);
        one.is_some_and(|one| {
            let is_many =
                matches!(one.get_bool("multi"), Ok(true)) || matches!(one.get_i32("limit"), Ok(0));
            is_many && one.get_document("q").is_ok_and(Document::is_empty)
        })
    };
    let ends = |stage: &str| {
        let stages = body.get_array("pipeline").into_iter().flatten();
        let mut stages = stages.filter_map(Bson::as_document);
        stages.any(|found| found.contains_key(stage))
    };
    let warning = match () {
        () if all("updates") => Some("updateMany"),
        () if all("deletes") => Some("deleteMany"),
        () if ends("$out") => Some("$out"),
        () if ends("$merge") => Some("$merge"),
        () => None,
    };
    Effect {
        warning,
        counts: command.answer == Answer::Written,
    }
}

/// What the server did.
#[derive(Debug, Default)]
pub struct Outcome {
    pub count: u64,
    pub error: Option<Error>,
    /// It is written, and the error only says that the other members may not have it yet.
    pub is_written: bool,
}

pub fn outcome(answer: &Document) -> Outcome {
    let number = |name| number_of(answer.get(name)).and_then(|number| u64::try_from(number).ok());
    let upserted = answer.get_array("upserted").map_or(0, Vec::len) as u64;
    let count = match number("nModified") {
        Some(modified) => modified + upserted,
        None => number("n").unwrap_or(0),
    };
    let errors = answer.get_array("writeErrors").ok();
    let failed = errors.and_then(|errors| errors.first()?.as_document());
    if let Some(failed) = failed {
        let mut error = refusal(failed);
        // Why a validator refuses the document.
        let details = failed.get_document("errInfo").ok();
        if let Some(details) = details.and_then(|info| info.get("details")) {
            error = error.and(&json(details));
        }
        return Outcome {
            count,
            error: Some(error),
            is_written: false,
        };
    }
    let unconfirmed = answer.get_document("writeConcernError").ok();
    Outcome {
        count,
        error: unconfirmed.map(|why| {
            refusal(why).and("It is written, but the other members of the replica set did not confirm it: they may lose it.")
        }),
        is_written: true,
    }
}

/// The error of a statement of the user, with what became of the documents.
pub fn told(body: &Document, count: u64, error: Error) -> Error {
    let code = match &error {
        Error::Server { code, .. } => code.as_deref().unwrap_or_default().to_owned(),
        Error::Connection(_) => {
            return error.and(
                "What this statement was writing may be written: look before you run it again.",
            );
        }
        _ => return error,
    };
    if body.contains_key("insert") {
        return match count {
            0 => error,
            1 => error.and("1 document was inserted, and stays."),
            count => error.and(&format!("{count} documents were inserted, and stay.")),
        };
    }
    let list = body.get_array("updates").or(body.get_array("deletes"));
    let one = list.ok().and_then(|list| list.first()?.as_document());
    let is_many = one.is_some_and(|one| {
        matches!(one.get_bool("multi"), Ok(true)) || matches!(one.get_i32("limit"), Ok(0))
    });
    // The server says 0, even after it changed some.
    match is_many && code != FAILED_TO_PARSE {
        true => error.and("Some documents may already be written: the server does not say how many, and nothing undoes them."),
        false => error,
    }
}

/// Whether a command that the server refused as a whole may have started to write.
pub fn may_have_started(error: &Error) -> bool {
    match error {
        Error::Connection(_) => true,
        Error::Server { code, .. } => code.as_deref() == Some(TIME_EXPIRED),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_the_command_of_a_statement() {
        for (text, body) in [
            (
                "db.a.insertOne({ x: 1 })",
                doc! { "insert": "a", "documents": [{ "x": 1 }] },
            ),
            (
                "db.a.insertMany([{ x: 1 }, {}], { ordered: false })",
                doc! { "insert": "a", "documents": [{ "x": 1 }, {}], "ordered": false },
            ),
            (
                "db.a.updateOne({ x: 1 }, { $set: { y: NumberLong(2) } }, { upsert: true, let: { z: 1 } })",
                doc! { "update": "a", "let": { "z": 1 }, "updates": [
                { "q": { "x": 1 }, "u": { "$set": { "y": 2_i64 } }, "multi": false, "upsert": true }] },
            ),
            (
                "db.a.updateMany({}, [{ $set: { y: '$x' } }])",
                doc! { "update": "a", "updates": [
                { "q": {}, "u": [{ "$set": { "y": "$x" } }], "multi": true }] },
            ),
            (
                "db.a.replaceOne({ x: 1 }, {})",
                doc! { "update": "a", "updates": [{ "q": { "x": 1 }, "u": {}, "multi": false }] },
            ),
            (
                "db.a.deleteOne({ x: 1 }, { hint: 'x_1' })",
                doc! { "delete": "a", "deletes": [{ "q": { "x": 1 }, "limit": 1, "hint": "x_1" }] },
            ),
            (
                "db.a.deleteMany({})",
                doc! { "delete": "a", "deletes": [{ "q": {}, "limit": 0 }] },
            ),
        ] {
            assert_eq!(command::read(text).unwrap().body, body, "{text}");
        }
    }

    #[test]
    fn refuses_what_means_something_else() {
        for text in [
            "db.a.insertOne()",
            "db.a.insertOne([{}])",
            "db.a.insertMany([])",
            "db.a.insertMany([1])",
            // Would replace the document.
            "db.a.updateOne({}, { x: 1 })",
            "db.a.updateOne({}, { $set: { x: 1 }, y: 1 })",
            "db.a.updateMany({}, {})",
            "db.a.updateMany({}, [])",
            "db.a.updateMany({ x: 1 })",
            "db.a.replaceOne({}, { $set: { x: 1 } })",
            "db.a.replaceOne({}, [{ $set: { x: 1 } }])",
            // Would delete them all.
            "db.a.deleteMany()",
            "db.a.deleteOne(null)",
            "db.a.deleteMany({}, { limit: 1 })",
            "db.a.deleteMany({}, {}, {})",
            "db.a.updateOne({}, { $set: { x: 1 } }, { multi: true })",
            "db.a.updateMany({}, { $set: { x: 1 } }, { sort: { x: 1 } })",
            "db.a.insertOne({}, { writeConcern: { w: 0 } })",
            "db.a.insertOne({}, { txnNumber: 1 })",
            "db.a.deleteOne({}).limit(1)",
            "db.a.deleteOne({}).explain()",
            "db.a.explain().deleteOne({})",
            "db.a.bulkWrite([])",
            "db.a.drop()",
            "db.insertOne({})",
        ] {
            assert!(command::read(text).is_err(), "{text}");
        }
    }

    #[test]
    fn warns_about_what_touches_everything() {
        for (text, warning) in [
            (
                "db.a.updateMany({}, { $set: { x: 1 } })",
                Some("updateMany"),
            ),
            ("// all\ndb.a.deleteMany({ /* all */ })", Some("deleteMany")),
            ("db.a.deleteMany({ x: 1 })", None),
            ("db.a.deleteOne({})", None),
            ("db.a.insertMany([{}])", None),
            (
                "db.a.aggregate([{ $match: {} }, { $out: 'b' }])",
                Some("$out"),
            ),
            ("db.aggregate([{ $merge: 'b' }])", Some("$merge")),
            ("db.a.aggregate([{ $match: { a: '$out' } }])", None),
            // It writes nothing.
            ("db.a.aggregate([{ $out: 'b' }]).explain()", None),
            ("db.a.deleteMany(", None),
        ] {
            assert_eq!(effect(text).warning, warning, "{text}");
        }
        assert!(effect("db.a.insertOne({})").counts);
        assert!(!effect("db.a.find({})").counts);
    }
}
