//! Reads the indexes of a database, and how often this server used them.

use std::collections::HashMap;

use bson::{Bson, Document};
use rowdeo_core::{
    Error, Result,
    indexes::{Catalog as Found, Counters, Index, UTC},
};

use crate::{
    client::{Catalog, Client, number_of},
    describe::code,
};

const NOT_FOUND: &str = "26";

/// Whether the collection went away since it was listed.
fn is_gone<T>(read: &Result<T>) -> bool {
    matches!(read, Err(Error::Server { code, .. }) if code.as_deref() == Some(NOT_FOUND))
}

pub async fn read(client: &mut Client, database: &str) -> Result<Found> {
    let collections = client
        .catalog(database, Catalog::Collections(None))
        .await?
        .into_iter()
        .filter(|one| matches!(one.get_str("type"), Ok("collection")))
        .filter_map(|one| one.get_str("name").ok().map(str::to_owned))
        .filter(|name| !name.starts_with("system."));
    let mut indexes = vec![];
    let mut refusal = None;
    for collection in collections.collect::<Vec<_>>() {
        let path = vec![database.to_owned(), collection];
        let own = client.catalog(database, Catalog::Indexes(&path[1])).await;
        if is_gone(&own) {
            continue;
        }
        let own = own?;
        let mut uses = HashMap::new();
        if refusal.is_none() {
            let found = client.catalog(database, Catalog::Uses(&path[1])).await;
            if is_gone(&found) {
                continue;
            }
            match found {
                Ok(found) => uses = count(&found),
                Err(Error::Server { message, .. }) => refusal = Some(message),
                Err(error) => return Err(error),
            }
        }
        indexes.extend(own.into_iter().map(|own| {
            let mut index = index(own);
            index.path.clone_from(&path);
            if let Some((uses, since)) = uses.remove(&index.name) {
                index.uses = Some(uses);
                index.since = since;
            }
            index
        }));
    }
    let counters = match refusal {
        Some(message) => Counters::Unknown {
            reason: format!(
                "The server refused to show its counters: {message}\nIt takes the role clusterMonitor, or the action indexStats on the database."
            ),
        },
        None => Counters::Known {
            since: None,
            notes: vec!["Each member of a replica set has its own counters, and these are those of the server that answered. They start again with it, and when an index changes.".into()],
        },
    };
    Ok(Found {
        indexes,
        keys: vec![],
        bare_keys: false,
        counters,
    })
}

/// How many times and since when, by index. Each shard has its own answer.
fn count(found: &[Document]) -> HashMap<String, (u64, Option<String>)> {
    let mut uses: HashMap<_, (u64, Option<String>)> = HashMap::new();
    for one in found {
        let (Ok(name), Ok(accesses)) = (one.get_str("name"), one.get_document("accesses")) else {
            continue;
        };
        let Some(ops) = number_of(accesses.get("ops")).and_then(|ops| u64::try_from(ops).ok())
        else {
            continue;
        };
        let since = accesses.get_datetime("since").ok();
        let since = since.and_then(|since| since.try_to_rfc3339_string().ok());
        // `2026-01-31T10:20:30.5Z`
        let since = since.and_then(|text| Some(text.get(..19)?.replace('T', " ") + UTC));
        let known = uses.entry(name.to_owned()).or_default();
        known.0 += ops;
        // The counts are only whole since the last one started.
        known.1 = known.1.take().max(since);
    }
    uses
}

fn index(mut own: Document) -> Index {
    own.remove("v");
    own.remove("ns");
    let is_true = |value: Option<Bson>| matches!(value, Some(Bson::Boolean(true)));
    let name = match own.remove("name") {
        Some(Bson::String(name)) => name,
        _ => String::new(),
    };
    let unique = is_true(own.remove("unique"));
    let hidden = is_true(own.remove("hidden"));
    own.remove("background");
    let key = own.remove("key");
    let key = key.as_ref().and_then(Bson::as_document);
    let mut plain = own.is_empty();
    let columns = key
        .into_iter()
        .flatten()
        .map(|(field, order)| match number_of(Some(order)) {
            Some(1) => field.clone(),
            Some(-1) => format!("{field} DESC"),
            _ => {
                plain = false;
                format!("{field}: {}", code(order))
            }
        });
    Index {
        columns: columns.collect(),
        // This one deletes the old documents.
        guards: unique || name == "_id_" || own.contains_key("expireAfterSeconds"),
        // Whatever else it has: a filter, a collation, texts, places…
        family: plain.then(|| "btree".into()),
        ordered: true,
        usable: !hidden,
        name,
        ..Index::default()
    }
}

#[cfg(test)]
mod tests {
    use bson::doc;

    use super::*;

    #[test]
    fn only_plain_indexes_are_compared() {
        let plain = index(doc! { "v": 2, "key": { "a": 1, "b": -1.0 }, "name": "x" });
        assert_eq!(plain.columns, ["a", "b DESC"]);
        assert!(plain.family.is_some() && plain.usable && !plain.guards);
        let old = index(doc! { "key": { "a": 1 }, "name": "x", "expireAfterSeconds": 60 });
        assert!(old.family.is_none() && old.guards);
        let hashed = index(doc! { "key": { "a": "hashed" }, "name": "x", "hidden": true });
        assert!(hashed.family.is_none() && !hashed.usable);
    }

    #[test]
    fn adds_up_the_shards() {
        let since = |millis| bson::DateTime::from_millis(millis);
        let one = |ops: i64, millis| doc! { "name": "x", "accesses": { "ops": ops, "since": since(millis) } };
        let uses = count(&[one(2, 5000), one(3, 1000)]);
        assert_eq!(uses["x"], (5, Some("1970-01-01 00:00:05 UTC".into())));
    }
}
