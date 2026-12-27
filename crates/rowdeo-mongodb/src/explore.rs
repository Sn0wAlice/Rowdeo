//! The dashboard of a collection. Nothing declares its fields: they are those of the documents that
//! it covers, with all their types.
//!
//! One command for each field, through `Client::run` like what the user writes. The server groups
//! the values and measures them, and what it says becomes the parts of `Exploration` here: only
//! this side knows how the grid and a filter write a value.

use std::sync::Arc;

use bson::{Bson, DateTime, Decimal128, Document, doc};
use chrono::NaiveDate;
use rowdeo_core::{
    Batch, Canceller, Cell, Column, Error, Execution, Exploration, ExploreQuery, Result,
    async_trait,
    explore::{BINS, DAY, Explored, LONGEST, MONDAY, MONTHS, Measure, SECONDS, Scope, VALUES},
};

use crate::{
    client::{Catalog, Client, number_of, opened},
    execution::MongoCanceller,
    find::{is_plain, key},
    parse,
    value::{self, MIXED, OTHERS, common, shell},
};

/// Above one of these, only some documents are read.
const WHOLE: u64 = 200_000;
const BYTES: u64 = 256 << 20;
/// At random, for each field. The server only picks documents one by one when it wants less than
/// one in twenty: otherwise it would read them all, then sort them.
const SAMPLE: u64 = 10_000;
const SPARSE: u64 = 20;
const FIRST: u64 = 100_000;
/// Fields with a card of their own: documents used as dictionaries may have thousands.
const FIELDS: usize = 200;
/// Seconds that the server may spend on one field.
const PATIENCE: i32 = 30;
/// When the user asks for every document.
const LONG_PATIENCE: i32 = 600;
const TIME_EXPIRED: &str = "50";
/// More than `BINS` and what the ends add: the answer makes no sense.
const MOST_BINS: i64 = 2 * BINS as i64;

/// What the server is asked for each field, in the order of `Exploration::statements`, which only
/// hold its number.
pub struct Exploring {
    client: Client,
    database: String,
    collection: String,
    /// The first stages: which documents.
    from: Vec<Document>,
    /// What the user wrote.
    filter: String,
    seconds: i32,
    fields: Vec<Field>,
    /// What is known of the last one, still to be read.
    rows: std::vec::IntoIter<Vec<Cell>>,
}

struct Field {
    explored: Explored,
    /// Its value in a document.
    expression: Bson,
    /// Its values can be grouped and shown.
    compared: bool,
}

pub async fn explore(
    mut client: Client,
    path: (&str, &str),
    query: &ExploreQuery,
) -> Result<(Exploring, Exploration)> {
    let (database, collection) = path;
    let filter = parse::filter(&query.filter)?;
    let seconds = if query.whole { LONG_PATIENCE } else { PATIENCE };
    let (scope, total) = scope(&mut client, path, query.whole, !filter.is_empty(), seconds).await?;
    let mut exploring = Exploring {
        client,
        database: database.into(),
        collection: collection.into(),
        from: first_stages(scope, filter),
        filter: query.filter.clone(),
        seconds,
        fields: vec![],
        rows: vec![].into_iter(),
    };
    let found = exploring.ask(discovery()).await?;
    exploring.fields = fields(&found);
    let exploration = Exploration {
        scope,
        total,
        columns: exploring
            .fields
            .iter()
            .map(|f| f.explored.clone())
            .collect(),
        statements: (0..exploring.fields.len())
            .map(|at| at.to_string())
            .collect(),
    };
    Ok((exploring, exploration))
}

/// What to read, and how many documents there are when that is known.
async fn scope(
    client: &mut Client,
    (database, collection): (&str, &str),
    whole: bool,
    is_filtered: bool,
    seconds: i32,
) -> Result<(Scope, Option<u64>)> {
    let only = Catalog::Collections(Some(collection));
    let found = client.catalog(database, only).await?;
    let is_collection = |one: &Document| matches!(one.get_str("type"), Ok("collection"));
    // The first ones, and not those that match among all: a rare value would have them all read.
    let first = |rows| match is_filtered {
        true => Scope::Among { rows },
        false => Scope::First { rows },
    };
    let mut ask = async |stages: Vec<Document>| {
        let command = aggregate(collection, stages, seconds);
        let answer = client
            .run(database, command)
            .await
            .map_err(explain(seconds))?;
        Ok::<_, Error>(opened(answer)?.1.pop().unwrap_or_default())
    };
    if found.iter().any(is_collection) {
        let stats = ask(vec![doc! { "$collStats": { "storageStats": {} } }]).await;
        let stats = match stats {
            Err(Error::Server { .. }) => None,
            other => other?.get_document("storageStats").ok().cloned(),
        };
        let number = |name| {
            let number = number_of(stats.as_ref()?.get(name))?;
            u64::try_from(number).ok()
        };
        if let (Some(count), Some(size)) = (number("count"), number("size")) {
            return Ok((bounded(count, size, whole, first), Some(count)));
        }
    }
    // A view and a time series do not know how many documents they have.
    if whole {
        return Ok((Scope::Whole, None));
    }
    let limit = doc! { "$limit": FIRST as i64 + 1 };
    let counted = ask(vec![limit, doc! { "$count": "n" }]).await?;
    let count = number_of(counted.get("n")).unwrap_or(0) as u64;
    Ok(match count <= FIRST {
        true => (Scope::Whole, Some(count)),
        false => (first(FIRST), None),
    })
}

fn bounded(count: u64, size: u64, whole: bool, first: impl Fn(u64) -> Scope) -> Scope {
    if whole || count <= WHOLE && size <= BYTES {
        return Scope::Whole;
    }
    let affordable = (BYTES / (size / count.max(1)).max(1)).max(1);
    let sample = SAMPLE.min(affordable);
    match sample * SPARSE < count {
        true => Scope::Sample { rows: sample },
        false => first(FIRST.min(affordable)),
    }
}

fn first_stages(scope: Scope, filter: Document) -> Vec<Document> {
    let some = match scope {
        Scope::Whole => None,
        Scope::Sample { rows } => Some(doc! { "$sample": { "size": rows as i64 } }),
        Scope::First { rows } | Scope::Among { rows } => Some(doc! { "$limit": rows as i64 }),
    };
    let matching = (!filter.is_empty()).then(|| doc! { "$match": filter });
    some.into_iter().chain(matching).collect()
}

fn aggregate(collection: &str, pipeline: Vec<Document>, seconds: i32) -> Document {
    doc! {
        "aggregate": collection,
        "pipeline": pipeline,
        "cursor": { "batchSize": FIELDS as i32 + 1 },
        "allowDiskUse": true,
        "maxTimeMS": seconds * 1000,
    }
}

fn explain(seconds: i32) -> impl Fn(Error) -> Error {
    move |error| match &error {
        Error::Server { code, .. } if code.as_deref() == Some(TIME_EXPIRED) => error.and(&format!(
            "Exploring lets the server spend {seconds} seconds on each field."
        )),
        _ => error,
    }
}

/// Every field with its types, the most common ones when there are too many.
fn discovery() -> Vec<Document> {
    let type_of = doc! { "$type": "$f.v" };
    // A UUID is only told from other bytes by its value.
    let uuid = doc! { "$cond": [
        { "$eq": [&type_of, "binData"] },
        { "$cond": [{ "$eq": [{ "$binarySize": "$f.v" }, 16] }, "$f.v", null] },
        null,
    ] };
    vec![
        doc! { "$project": { "_id": 0, "f": { "$objectToArray": "$$ROOT" } } },
        doc! { "$unwind": { "path": "$f", "includeArrayIndex": "i" } },
        doc! { "$group": {
            "_id": { "k": "$f.k", "t": type_of },
            "at": { "$sum": "$i" },
            "n": { "$sum": 1 },
            "uuid": { "$first": uuid },
        } },
        doc! { "$group": {
            "_id": "$_id.k",
            "at": { "$sum": "$at" },
            "n": { "$sum": "$n" },
            "types": { "$push": { "t": "$_id.t", "uuid": "$uuid" } },
        } },
        doc! { "$sort": { "n": -1, "_id": 1 } },
        doc! { "$limit": FIELDS as i32 + 1 },
    ]
}

fn fields(found: &[Document]) -> Vec<Field> {
    let has_more = found.len() > FIELDS;
    let mut found: Vec<_> = found
        .iter()
        .take(FIELDS)
        .filter_map(|one| {
            let types: Vec<_> = one.get_array("types").ok()?.iter().collect();
            let types = types
                .into_iter()
                .filter_map(|one| type_in(one.as_document()?));
            Some((
                // Where it is on average: a document may miss the fields before it.
                1000 * number_of(one.get("at"))? / number_of(one.get("n"))?.max(1),
                one.get_str("_id").ok()?.to_owned(),
                types.collect::<Vec<_>>(),
            ))
        })
        .collect();
    // As in the documents, where `_id` comes first.
    found.sort();
    let names: Vec<_> = found.iter().map(|(_, name, _)| name.clone()).collect();
    let mut fields: Vec<_> = found
        .into_iter()
        .map(|(_, name, types)| Field::new(name, &types))
        .collect();
    if has_more {
        let all = doc! { "$map": { "input": { "$objectToArray": "$$ROOT" }, "in": "$$this.k" } };
        let others = doc! { "$setDifference": [all, { "$literal": names }] };
        let some = doc! { "$gt": [{ "$size": others }, 0] };
        fields.push(Field {
            explored: Explored {
                name: OTHERS.into(),
                type_name: "object".into(),
                measure: Measure::Other,
            },
            expression: doc! { "$cond": [some, "$$ROOT", "$$REMOVE"] }.into(),
            compared: false,
        });
    }
    fields
}

fn type_in(one: &Document) -> Option<String> {
    let uuid = one.get("uuid").map(value::type_name);
    match (one.get_str("t").ok()?, uuid) {
        ("binData", Some("uuid")) => Some("uuid".into()),
        (name, _) => Some(name.into()),
    }
}

impl Field {
    fn new(name: String, types: &[String]) -> Self {
        let mut names = types.iter().map(|name| &**name);
        let first = names.next().unwrap_or("null");
        let type_name = names.fold(first, common).to_owned();
        let is_compared = |name: &String| {
            value::kind(name).is_number()
                || matches!(
                    &**name,
                    "string" | "bool" | "date" | "objectId" | "uuid" | "null"
                )
        };
        let compared = type_name != "null" && types.iter().all(is_compared);
        let measure = match &*type_name {
            _ if !compared => Measure::Other,
            "date" => Measure::Time,
            name if value::kind(name).is_number() => Measure::Number,
            _ => Measure::Value,
        };
        let expression = match is_plain(&name) {
            true => format!("${name}").into(),
            // It would look for `b` inside `a`.
            false => {
                doc! { "$getField": { "field": { "$literal": &name }, "input": "$$ROOT" } }.into()
            }
        };
        Self {
            explored: Explored {
                name,
                type_name,
                measure,
            },
            expression,
            compared,
        }
    }

    /// What follows the first stages. The documents are read once, and everything after the
    /// groups works on them.
    fn stages(&self) -> Vec<Document> {
        let mut group = doc! {
            "t": { "$type": "$v" },
            "e": { "$in": ["$v", { "$literal": ["", [], {}] }] },
        };
        if self.compared {
            group.insert("v", "$v");
        }
        let own = doc! { "t": "$_id.t", "e": "$_id.e", "n": "$n" };
        let mut stages = vec![
            doc! { "$project": { "_id": 0, "v": self.expression.clone() } },
            doc! { "$group": { "_id": group, "n": { "$sum": 1 } } },
            // The int 1 and the double 1.0 are the same value, of two types.
            match self.compared {
                true => doc! { "$group": {
                    "_id": "$_id.v", "n": { "$sum": "$n" }, "types": { "$push": own },
                } },
                false => doc! { "$project": { "_id": null, "n": 1, "types": [own] } },
            },
        ];
        let mut parts = doc! { "types": [
            { "$unwind": "$types" },
            { "$group": { "_id": { "t": "$types.t", "e": "$types.e" }, "n": { "$sum": "$types.n" } } },
        ] };
        if self.compared {
            let filled = doc! { "$match": { "_id": { "$ne": null } } };
            let is_text = doc! { "$eq": [{ "$type": "$_id" }, "string"] };
            let cut = doc! { "$substrCP": ["$_id", 0, LONGEST + 1] };
            parts.insert("distinct", [filled.clone(), doc! { "$count": "n" }]);
            parts.insert("values", [
                filled,
                doc! { "$sort": { "n": -1, "_id": 1 } },
                doc! { "$limit": VALUES },
                doc! { "$project": { "_id": 0, "n": 1, "v": { "$cond": [is_text, cut, "$_id"] } } },
            ]);
        }
        let is_measured = match self.explored.measure {
            Measure::Number => {
                parts.insert("ends", number_ends());
                let is_whole = matches!(&*self.explored.type_name, "int" | "long");
                parts.insert("bins", number_bins(is_whole));
                Some(finite())
            }
            Measure::Time => {
                parts.insert("ends", time_ends());
                parts.insert("bins", time_bins());
                Some(doc! { "$eq": [{ "$type": "$_id" }, "date"] })
            }
            _ => None,
        };
        if let Some(is_measured) = is_measured {
            // Bins need both ends. This one can use the disk, unlike `$facet`.
            let value = doc! { "$cond": [is_measured, "$_id", null] };
            stages.push(doc! { "$setWindowFields": { "output": {
                "low": { "$min": value.clone() },
                "high": { "$max": value },
            } } });
        }
        stages.push(doc! { "$facet": parts });
        stages
    }
}

/// Neither NaN, which comes before every number, nor an infinity.
fn finite() -> Document {
    doc! { "$and": [
        { "$isNumber": "$_id" },
        { "$gt": ["$_id", f64::NEG_INFINITY] },
        { "$lt": ["$_id", f64::INFINITY] },
    ] }
}

fn number_ends() -> Vec<Document> {
    let total = doc! { "$multiply": [{ "$toDecimal": "$_id" }, "$n"] };
    vec![
        doc! { "$match": { "_id": { "$type": "number", "$ne": f64::NAN } } },
        doc! { "$group": {
            "_id": null,
            "min": { "$min": "$_id" },
            "max": { "$max": "$_id" },
            "sum": { "$sum": total },
            "n": { "$sum": "$n" },
        } },
        doc! { "$project": { "min": 1, "max": 1, "mean": { "$divide": ["$sum", "$n"] } } },
    ]
}

fn time_ends() -> Vec<Document> {
    vec![
        doc! { "$match": { "_id": { "$type": "date" } } },
        doc! { "$group": { "_id": null, "min": { "$min": "$_id" }, "max": { "$max": "$_id" } } },
    ]
}

fn to(name: &str, input: Document) -> Document {
    doc! { "$convert": { "input": input, "to": name, "onError": null, "onNull": null } }
}

/// The width is 1, 2, 5 or 10 times `1E<e>`, in decimals: they are exact.
fn number_bins(is_whole: bool) -> Vec<Document> {
    let span = doc! { "$subtract": [{ "$toDecimal": "$high" }, { "$toDecimal": "$low" }] };
    let power = to("int", doc! { "$floor": { "$log10": "$raw" } });
    let power = match is_whole {
        true => doc! { "$max": [0, power] },
        false => power,
    };
    let within = |times: i32| doc! { "$lte": ["$raw", { "$multiply": ["$ten", times] }] };
    let times = doc! { "$switch": {
        "branches": [
            { "case": within(1), "then": 1 },
            { "case": within(2), "then": 2 },
            { "case": within(5), "then": 5 },
        ],
        "default": 10,
    } };
    let width = doc! { "$multiply": ["$ten", "$m"] };
    let place = doc! { "$floor": { "$divide": [{ "$toDecimal": "$_id" }, width] } };
    vec![
        doc! { "$match": { "$expr": { "$and": [finite(), { "$lt": ["$low", "$high"] }] } } },
        doc! { "$set": { "raw": { "$divide": [span, BINS] } } },
        doc! { "$set": { "e": power } },
        doc! { "$set": { "ten": to("decimal", doc! { "$concat": ["1E", { "$toString": "$e" }] }) } },
        doc! { "$set": { "m": times } },
        doc! { "$group": {
            "_id": { "k": to("long", place), "m": "$m", "e": "$e" }, "n": { "$sum": "$n" },
        } },
    ]
}

/// Weeks start on Monday, and long periods are cut in months.
fn time_bins() -> Vec<Document> {
    let first = |steps: &[u32], unit: u32| -> Vec<Document> {
        let longest = |step: u32| i64::from(step) * i64::from(unit) * i64::from(BINS);
        let case = |step: &u32| {
            doc! {
                "case": { "$lte": ["$span", longest(*step)] }, "then": *step,
            }
        };
        steps.iter().map(case).collect()
    };
    let chosen =
        |branches: Vec<Document>| doc! { "$switch": { "branches": branches, "default": null } };
    let seconds = doc! { "$add": [{ "$divide": [{ "$toLong": "$_id" }, 1000] }, MONDAY] };
    let months = doc! { "$add": [
        { "$multiply": [{ "$year": "$_id" }, 12] }, { "$month": "$_id" }, -1,
    ] };
    let place =
        |of: Document, width: &str| to("long", doc! { "$floor": { "$divide": [of, width] } });
    let span = doc! { "$divide": [{ "$subtract": ["$high", "$low"] }, 1000] };
    // The server has no calendar for the others.
    let [start, end] =
        [(1, 1), (10_000, 1)].map(|(year, month)| Bson::DateTime(month_start(year, month)));
    vec![
        doc! { "$match": { "$expr": { "$and": [
            { "$eq": [{ "$type": "$_id" }, "date"] },
            { "$lt": ["$low", "$high"] },
            { "$gte": ["$low", start] },
            { "$lt": ["$high", end] },
        ] } } },
        doc! { "$set": { "span": span } },
        doc! { "$set": { "s": chosen(first(&SECONDS, 1)), "m": chosen(first(&MONTHS, 28 * DAY)) } },
        doc! { "$group": {
            "_id": { "$cond": [
                { "$ne": ["$s", null] },
                { "s": "$s", "k": place(seconds, "$s") },
                { "m": "$m", "k": place(months, "$m") },
            ] },
            "n": { "$sum": "$n" },
        } },
    ]
}

fn month_start(year: i32, month: u32) -> DateTime {
    let day = NaiveDate::from_ymd_opt(year, month, 1).unwrap_or_default();
    DateTime::from_millis(
        day.and_hms_opt(0, 0, 0)
            .unwrap_or_default()
            .and_utc()
            .timestamp_millis(),
    )
}

/// The first number that a bin holds, as the grid writes the numbers of this type, and as a filter
/// does. No filter where a number is not the same one in all the types of the column.
fn bound(type_name: &str, k: i64, times: i64, power: i64) -> Option<(String, Option<String>)> {
    let number = i128::from(k) * i128::from(times);
    // As digits: neither a double nor the type of the server would write all of them.
    let digits = number.unsigned_abs().to_string();
    let sign = if number < 0 { "-" } else { "" };
    let text = match power {
        _ if number == 0 => "0".into(),
        0..=40 => format!("{sign}{digits}{}", "0".repeat(power as usize)),
        -40..0 => {
            let after = power.unsigned_abs() as usize;
            let digits = format!("{digits:0>width$}", width = after + 1);
            let (whole, part) = digits.split_at(digits.len() - after);
            let text = format!("{sign}{whole}.{part}");
            text.trim_end_matches('0').trim_end_matches('.').into()
        }
        _ => format!("{sign}{digits}E{power}"),
    };
    let written = match type_name {
        "double" => Some(Bson::Double(text.parse().ok()?)),
        "decimal" => Some(Bson::Decimal128(text.parse::<Decimal128>().ok()?)),
        _ => text.parse::<i64>().ok().map(Bson::Int64),
    };
    let written = written.map(|value| match value {
        Bson::Int64(number) => i32::try_from(number).map_or(value, Bson::Int32),
        value => value,
    });
    Some((text, written.map(|value| shell(&value))))
}

/// The same for a date.
fn moment(k: i64, seconds: Option<i64>, months: Option<i64>) -> Option<(String, Option<String>)> {
    let date = match (seconds, months) {
        (Some(step), _) => DateTime::from_millis((k * step - i64::from(MONDAY)) * 1000),
        (_, Some(step)) => {
            let month = k * step;
            let year = i32::try_from(month.div_euclid(12)).ok()?;
            month_start(year, month.rem_euclid(12) as u32 + 1)
        }
        _ => return None,
    };
    let date = Bson::DateTime(date);
    Some((value::text(&date), Some(shell(&date))))
}

/// What the server found in a field, as `Exploration` describes it.
fn parts(field: &Field, filter: &str, found: &Document) -> Vec<Vec<Cell>> {
    let Explored {
        name, type_name, ..
    } = &field.explored;
    let list = |name: &str| {
        let all = found.get_array(name).into_iter().flatten();
        all.filter_map(Bson::as_document)
    };
    let count = |one: &Document| number_of(one.get("n")).unwrap_or(0);
    // Only for the fields that a filter can name.
    let narrowed = |test: String| {
        let own = is_plain(name).then(|| format!("{{ {}: {test} }}", key(name)))?;
        Some(match filter.trim() {
            "" => own,
            // The line break ends a comment.
            filter => format!("{{ $and: [{filter}\n, {own}] }}"),
        })
    };
    let mut rows: Vec<Vec<Cell>> = vec![];
    let mut add = |part: &str, value: Cell, upper: Cell, n: Option<i64>, filter: Cell| {
        rows.push(vec![
            Some(part.into()),
            value,
            upper,
            n.map(|n| n.to_string()),
            filter,
        ]);
    };

    // By type, and how many of them are empty.
    let mut types: Vec<(&str, i64)> = vec![];
    let mut empty: Vec<(&str, i64)> = vec![];
    for one in list("types") {
        let Ok(id) = one.get_document("_id") else {
            continue;
        };
        let of = match id.get_str("t").unwrap_or_default() {
            "binData" if type_name == "uuid" => "uuid",
            of => of,
        };
        match types.iter_mut().find(|(known, _)| *known == of) {
            Some((_, n)) => *n += count(one),
            None => types.push((of, count(one))),
        }
        if matches!(id.get_bool("e"), Ok(true)) {
            empty.push((of, count(one)));
        }
    }
    types.sort_by_key(|(name, n)| (-n, *name));
    let sum = |all: &[(&str, i64)]| all.iter().map(|(_, n)| n).sum::<i64>();
    let has = |name: &str| types.iter().any(|(known, _)| *known == name);
    let filled = |name: &str| !matches!(name, "missing" | "null" | "undefined");
    let (all, there) = (sum(&types), types.iter().filter(|(name, _)| filled(name)));
    add("rows", None, None, Some(all), None);
    add(
        "filled",
        None,
        None,
        Some(there.map(|(_, n)| n).sum()),
        None,
    );
    for (of, n) in &types {
        let test = match *of {
            "missing" => "{ $exists: false }".into(),
            "array" => r#"{ $type: "array" }"#.into(),
            of => {
                let of = if of == "uuid" { "binData" } else { of };
                // The server also looks inside lists.
                let list = if has("array") {
                    r#", $not: { $type: "array" }"#
                } else {
                    ""
                };
                format!(r#"{{ $type: "{of}"{list} }}"#)
            }
        };
        add("type", Some((*of).into()), None, Some(*n), narrowed(test));
    }
    if !empty.is_empty() {
        let test = match &empty[..] {
            [("string", _)] if !has("array") => Some(r#""""#),
            [("array", _)] => Some("{ $size: 0 }"),
            [("object", _)] if !has("array") => Some("{ $eq: {} }"),
            _ => None,
        };
        let test = test.and_then(|test| narrowed(test.into()));
        add("empty", None, None, Some(sum(&empty)), test);
    }
    if field.compared {
        let distinct = list("distinct").next().map_or(0, count);
        add("distinct", None, None, Some(distinct), None);
    }
    let shown = |value: &Bson| match type_name == MIXED {
        true => value::json(value),
        false => value::text(value),
    };
    for one in list("ends") {
        for end in ["min", "max", "mean"] {
            let value = one.get(end).map(shown);
            // An infinity, or the mean of one.
            let is_known = |text: &String| end != "mean" || !text.contains(['N', 'I']);
            if let Some(text) = value.filter(is_known) {
                add(end, Some(text), None, None, None);
            }
        }
    }

    let mut bins: Vec<(Option<i64>, i64, &Document)> = list("bins")
        .filter_map(|one| {
            let id = one.get_document("_id").ok()?;
            Some((number_of(id.get("k")), count(one), id))
        })
        .collect();
    bins.sort_by_key(|(k, ..)| *k);
    if let (Some((Some(first), _, id)), Some((Some(last), ..))) = (bins.first(), bins.last())
        && last - first <= MOST_BINS
    {
        let width = |name: &str| number_of(id.get(name));
        let edge = |k: i64| match (width("m"), width("e")) {
            (Some(times), Some(power)) => bound(type_name, k, times, power),
            (months, _) => moment(k, width("s"), months),
        };
        for k in *first..=*last {
            let n = bins.iter().find(|(place, ..)| *place == Some(k));
            let (Some(low), Some(high)) = (edge(k), edge(k + 1)) else {
                continue;
            };
            let test = low.1.zip(high.1);
            let test = test.map(|(low, high)| format!("{{ $gte: {low}, $lt: {high} }}"));
            let filter = test.and_then(&narrowed);
            add(
                "bin",
                Some(low.0),
                Some(high.0),
                Some(n.map_or(0, |(_, n, _)| *n)),
                filter,
            );
        }
    }

    for one in list("values") {
        let Some(value) = one.get("v") else {
            continue;
        };
        let text = shown(value);
        let is_long = text.chars().count() > LONGEST as usize;
        let filter = (!is_long).then(|| shell(value));
        // An object would be read as operators.
        let filter = filter.map(|text| match text.starts_with('{') {
            true => format!("{{ $eq: {text} }}"),
            false => text,
        });
        let text = text.chars().take(LONGEST as usize).collect();
        add(
            "value",
            Some(text),
            None,
            Some(count(one)),
            filter.and_then(&narrowed),
        );
    }
    rows
}

impl Exploring {
    async fn ask(&mut self, stages: Vec<Document>) -> Result<Vec<Document>> {
        let pipeline = self.from.iter().cloned().chain(stages).collect();
        let command = aggregate(&self.collection, pipeline, self.seconds);
        let answer = self.client.run(&self.database, command).await;
        let (mut cursor, mut all) = opened(answer.map_err(explain(self.seconds))?)?;
        while cursor.id != 0 {
            all.extend(self.client.more(&mut cursor, FIELDS as i32).await?);
        }
        Ok(all)
    }
}

#[async_trait]
impl Execution for Exploring {
    fn canceller(&self) -> Arc<dyn Canceller> {
        Arc::new(MongoCanceller(self.client.socket.clone()))
    }

    async fn start(&mut self, statement: &str) -> Result<Vec<Column>> {
        let field = statement.parse::<usize>().ok();
        let Some(at) = field.filter(|at| *at < self.fields.len()) else {
            return Err(Error::Unsupported("there is no such field".into()));
        };
        let found = self.ask(self.fields[at].stages()).await?;
        self.rows = parts(
            &self.fields[at],
            &self.filter,
            found.first().unwrap_or(&Document::new()),
        )
        .into_iter();
        let column = |name: &str| Column {
            name: name.into(),
            type_name: "string".into(),
        };
        Ok(["part", "value", "upper", "count", "filter"]
            .map(column)
            .into())
    }

    async fn next_batch(&mut self, max_rows: usize) -> Result<Batch> {
        let mut batch = Batch::default();
        while !batch.is_full(max_rows) {
            let Some(row) = self.rows.next() else {
                batch.done = true;
                break;
            };
            batch.push(row);
        }
        Ok(batch)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::value::NUMBER;

    #[test]
    fn reads_no_more_than_it_must() {
        let first = |rows| Scope::First { rows };
        let of = |count, size, whole| bounded(count, size, whole, first);
        assert_eq!(of(0, 0, false), Scope::Whole);
        assert_eq!(of(WHOLE, BYTES, false), Scope::Whole);
        assert_eq!(of(u64::MAX, u64::MAX, true), Scope::Whole);
        assert_eq!(
            of(WHOLE + 1, 1 << 20, false),
            Scope::Sample { rows: SAMPLE }
        );
        // Documents of 1 MB: a sample of 256 would have the server read all of the 5000.
        assert_eq!(of(5000, 5000 << 20, false), first(256));
        assert_eq!(
            of(1_000_000, 1_000_000 << 20, false),
            Scope::Sample { rows: 256 }
        );
    }

    #[test]
    fn writes_the_ends_of_bins() {
        let some = |text: &str, filter: &str| Some((text.into(), Some(filter.into())));
        assert_eq!(bound("int", -3, 5, 1), some("-150", "-150"));
        assert_eq!(bound("double", 3, 1, -1), some("0.3", "0.3"));
        assert_eq!(bound("double", 2, 5, -1), some("1", "1.0"));
        assert_eq!(
            bound("decimal", -7, 2, -2),
            some("-0.14", "NumberDecimal(\"-0.14\")")
        );
        assert_eq!(bound(NUMBER, 5, 1, -1), Some(("0.5".into(), None)));
        assert_eq!(bound(NUMBER, 0, 1, -1), some("0", "0"));
        assert_eq!(bound("long", i64::MAX, 10, 0).unwrap().1, None);
        assert_eq!(
            moment(0, Some(604_800), None).unwrap().0,
            "1969-12-29 00:00:00+00"
        );
        assert_eq!(
            moment(24_301, None, Some(1)).unwrap().0,
            "2025-02-01 00:00:00+00"
        );
    }
}
