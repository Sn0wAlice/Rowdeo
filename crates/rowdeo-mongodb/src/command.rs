//! What a statement asks the server.

use bson::{Bson, Document, doc};
use rowdeo_core::Result;

use crate::{
    parse::{Call, Step, error_on, statement},
    write,
};

/// Documents of the first answer, which give their columns to the result, and of each next one.
pub const BATCH: i32 = 1000;

const KNOWN: &str = "Rowdeo runs find, findOne, aggregate, countDocuments, estimatedDocumentCount and distinct on a collection, and explain on these. On a read-write connection, also insertOne, insertMany, updateOne, updateMany, replaceOne, deleteOne and deleteMany";

#[derive(Debug, PartialEq)]
pub struct Command {
    /// When it is not the one of the connection.
    pub database: Option<String>,
    pub body: Document,
    pub answer: Answer,
}

#[derive(Debug, PartialEq)]
pub enum Answer {
    Documents,
    /// The name of its column.
    Values(String),
    /// Its field in the answer.
    Count,
    Plan,
    /// How many documents were written.
    Written,
}

pub fn read(text: &str) -> Result<Command> {
    let mut steps = statement(text)?.into_iter().peekable();
    let mut database = None;
    let mut names: Vec<String> = vec![];
    let mut verbosity: Option<Bson> = None;
    // Up to the call that says what to do.
    let call = loop {
        match steps.next() {
            None => return Err(error_on(1, format!("There is nothing to run: {KNOWN}."))),
            Some(Step::Name(name)) => names.push(name),
            Some(Step::Call(call)) => match (&*call.name, names.is_empty()) {
                ("getSiblingDB", true) => database = Some(only_text(call)?),
                ("getCollection", true) => names.push(only_text(call)?),
                ("explain", false) if steps.peek().is_some() => {
                    verbosity = Some(explained(call)?);
                }
                _ => break call,
            },
        }
    };
    let collection = names.join(".");
    let (mut body, mut answer) = start(&collection, call)?;
    for step in steps {
        match step {
            Step::Call(call) if call.name == "explain" && verbosity.is_none() => {
                verbosity = Some(explained(call)?);
            }
            Step::Call(call) => (body, answer) = refine(body, answer, call)?,
            Step::Name(name) => {
                return Err(error_on(1, format!("{name} is not a call: ( is missing.")));
            }
        }
    }
    if let Some(verbosity) = verbosity {
        if answer == Answer::Written {
            return Err(error_on(1, "explain: it only goes with what reads."));
        }
        body.remove("batchSize");
        body = doc! { "explain": body, "verbosity": verbosity };
        answer = Answer::Plan;
    }
    Ok(Command {
        database,
        body,
        answer,
    })
}

fn start(collection: &str, call: Call) -> Result<(Document, Answer)> {
    let Call {
        name,
        arguments,
        line,
    } = call;
    let refuse = |why: &str| Err(error_on(line, format!("{name}: {why}.")));
    if collection.is_empty() && name != "aggregate" {
        return refuse(KNOWN);
    }
    if write::NAMES.contains(&&*name) {
        let body = write::command(collection, &name, arguments);
        return match body {
            Ok(body) => Ok((body, Answer::Written)),
            Err(why) => refuse(&why),
        };
    }
    let mut arguments = arguments.into_iter();
    let mut next = || arguments.next().filter(|value| *value != Bson::Null);
    let (mut body, answer, options, allowed) = match &*name {
        "find" | "findOne" => {
            let mut body = doc! { "find": collection };
            for field in ["filter", "projection"] {
                if let Some(value) = next() {
                    body.insert(field, value);
                }
            }
            if name == "findOne" {
                body.extend(doc! { "limit": 1, "singleBatch": true });
            } else {
                body.insert("batchSize", BATCH);
            }
            (body, Answer::Documents, next(), &FIND[..])
        }
        "aggregate" => {
            let pipeline = match next() {
                Some(Bson::Array(stages)) => stages,
                None => vec![],
                Some(_) => return refuse("its stages go in a list, such as [{ $match: {} }]"),
            };
            let source = match collection {
                "" => Bson::Int32(1),
                name => name.into(),
            };
            let body = doc! {
                "aggregate": source,
                "pipeline": pipeline,
                "cursor": { "batchSize": BATCH },
            };
            (body, Answer::Documents, next(), &AGGREGATE[..])
        }
        // As the shell does. `count` without a filter does not read the documents: it is wrong after a
        // crash, and includes what a transaction has not written yet.
        "countDocuments" => {
            let filter = next().unwrap_or(doc! {}.into());
            let mut pipeline = vec![Bson::from(doc! { "$match": filter })];
            let mut options = next();
            if let Some(Bson::Document(options)) = &mut options {
                for (option, stage) in [("skip", "$skip"), ("limit", "$limit")] {
                    if let Some(value) = options.remove(option) {
                        pipeline.push(doc! { stage: value }.into());
                    }
                }
            }
            pipeline.push(doc! { "$group": { "_id": 1, "n": { "$sum": 1 } } }.into());
            let body = doc! { "aggregate": collection, "pipeline": pipeline, "cursor": {} };
            (
                body,
                Answer::Count,
                options,
                &["collation", "hint", "maxTimeMS"][..],
            )
        }
        "estimatedDocumentCount" => (
            doc! { "count": collection },
            Answer::Count,
            next(),
            &["maxTimeMS"][..],
        ),
        "distinct" => {
            let Some(Bson::String(field)) = next() else {
                return refuse("the name of a field goes first, between quotes");
            };
            let query = next().unwrap_or(doc! {}.into());
            let body = doc! { "distinct": collection, "key": &field, "query": query };
            (
                body,
                Answer::Values(field),
                next(),
                &["collation", "hint", "maxTimeMS"][..],
            )
        }
        _ => return refuse(KNOWN),
    };
    match options {
        None => {}
        Some(Bson::Document(options)) => {
            for (option, value) in options {
                if !allowed.contains(&&*option) {
                    return refuse(&format!("Rowdeo does not know the option {option}"));
                }
                body.insert(option, value);
            }
        }
        Some(_) => return refuse("its options go in an object"),
    }
    if arguments.next().is_some() {
        return refuse("it has too many values");
    }
    Ok((body, answer))
}

const FIND: [&str; 11] = [
    "sort",
    "limit",
    "skip",
    "hint",
    "collation",
    "comment",
    "maxTimeMS",
    "allowDiskUse",
    "let",
    "min",
    "max",
];
const AGGREGATE: [&str; 6] = [
    "allowDiskUse",
    "collation",
    "comment",
    "hint",
    "let",
    "maxTimeMS",
];

/// A call on what the previous one found.
fn refine(mut body: Document, answer: Answer, call: Call) -> Result<(Document, Answer)> {
    let Call {
        name,
        mut arguments,
        line,
    } = call;
    let is_find = body.contains_key("find") && !body.contains_key("singleBatch");
    let is_documents = is_find || (body.contains_key("aggregate") && answer == Answer::Documents);
    let option = match &*name {
        // They only change how the shell shows or reads the documents.
        "toArray" | "pretty" if is_documents && arguments.is_empty() => return Ok((body, answer)),
        "batchSize" if is_documents && arguments.len() == 1 => return Ok((body, answer)),
        "count" if is_find && arguments.is_empty() => {
            let mut count = doc! { "count": body.remove("find") };
            for (from, to) in [
                ("filter", "query"),
                ("limit", "limit"),
                ("skip", "skip"),
                ("hint", "hint"),
                ("collation", "collation"),
                ("maxTimeMS", "maxTimeMS"),
            ] {
                if let Some(value) = body.remove(from) {
                    count.insert(to, value);
                }
            }
            return Ok((count, Answer::Count));
        }
        "allowDiskUse" if is_find && arguments.is_empty() => {
            arguments.push(true.into());
            "allowDiskUse"
        }
        "projection" if is_find => "projection",
        option if is_find && option != "let" && FIND.contains(&option) => option,
        "hint" | "collation" | "maxTimeMS" | "comment" if is_documents => &name,
        _ => {
            let known = "it does not go here, or Rowdeo does not know it";
            return Err(error_on(line, format!("{name}: {known}.")));
        }
    };
    let [value] = &mut arguments[..] else {
        return Err(error_on(line, format!("{name}: it takes one value.")));
    };
    body.insert(option, std::mem::replace(value, Bson::Null));
    Ok((body, answer))
}

fn only_text(call: Call) -> Result<String> {
    match <[Bson; 1]>::try_from(call.arguments) {
        Ok([Bson::String(text)]) => Ok(text),
        _ => {
            let message = format!("{}: it takes one name, between quotes.", call.name);
            Err(error_on(call.line, message))
        }
    }
}

fn explained(call: Call) -> Result<Bson> {
    if call.arguments.is_empty() {
        return Ok("queryPlanner".into());
    }
    only_text(call).map(Bson::String)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_the_command_of_a_statement() {
        for (text, body) in [
            (
                "db.a.b.find({ x: 1 }, { y: 1 }).sort({ z: -1 }).skip(2).limit(3).toArray()",
                doc! { "find": "a.b", "filter": { "x": 1 }, "projection": { "y": 1 },
                "batchSize": BATCH, "sort": { "z": -1 }, "skip": 2, "limit": 3 },
            ),
            (
                "db.getCollection('a').findOne()",
                doc! { "find": "a", "limit": 1, "singleBatch": true },
            ),
            (
                "db.a.aggregate([{ $match: {} }], { allowDiskUse: false })",
                doc! { "aggregate": "a", "pipeline": [{ "$match": {} }],
                "cursor": { "batchSize": BATCH }, "allowDiskUse": false },
            ),
            (
                "db.a.find({ x: 1 }).limit(5).count()",
                doc! { "count": "a", "query": { "x": 1 }, "limit": 5 },
            ),
            (
                "db.a.distinct('x', { y: 1 })",
                doc! { "distinct": "a", "key": "x", "query": { "y": 1 } },
            ),
            (
                "db.a.explain('executionStats').countDocuments()",
                doc! {
                    "explain": {
                        "aggregate": "a",
                        "pipeline": [{ "$match": {} }, { "$group": { "_id": 1, "n": { "$sum": 1 } } }],
                        "cursor": {},
                    },
                    "verbosity": "executionStats",
                },
            ),
            (
                "db.a.find().explain()",
                doc! { "explain": { "find": "a" }, "verbosity": "queryPlanner" },
            ),
        ] {
            assert_eq!(read(text).unwrap().body, body, "{text}");
        }
        let elsewhere = read("db.getSiblingDB('o').a.find()").unwrap();
        assert_eq!(elsewhere.database.as_deref(), Some("o"));
    }

    #[test]
    fn refuses_the_rest() {
        for text in [
            "db.dropDatabase()",
            "db.a.drop()",
            "db.a",
            "db.a.find().forEach(1)",
            "db.a.find({}, {}, { readConcern: {} })",
            "db.a.aggregate([], { writeConcern: {} })",
            "db.a.aggregate([], { cursor: {} })",
            "db.a.findOne().sort({})",
            "db.a.find().sort()",
            "db.a.find().let({})",
            "db.a.find({}, {}, {}, 1)",
            "db.runCommand({ drop: 'a' })",
            "db.a.find().limit",
        ] {
            assert!(read(text).is_err(), "{text}");
        }
    }
}
