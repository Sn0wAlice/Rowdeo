//! What the server does now, and how to stop an operation. None of these commands holds anything
//! that the user wrote, except the number of an operation, on a read-write connection.

use bson::{Bson, Document, doc};
use rowdeo_core::{
    Error, Planned, Result,
    activity::{
        Activity, End, Figure, HEAVIEST, Heaviest, Heavy, Link, Replication, Running, State, Unit,
    },
};

use crate::{
    client::{Catalog, Client, opened},
    describe::code,
    value::quoted,
};

const NO_REPLICATION: &str = "76";

/// Added by the drivers and the servers: they say nothing of what was asked.
const NOISE: [&str; 7] = [
    "lsid",
    "$db",
    "$clusterTime",
    "$readPreference",
    "$configServerState",
    "apiVersion",
    "signature",
];

fn text(document: &Document, name: &str) -> Option<String> {
    let text = document.get_str(name).ok()?;
    (!text.is_empty()).then(|| text.to_owned())
}

fn number(document: &Document, path: &[&str]) -> Option<f64> {
    let (last, parents) = path.split_last()?;
    let mut document = document;
    for parent in parents {
        document = document.get_document(parent).ok()?;
    }
    match document.get(last)? {
        Bson::Int32(number) => Some(f64::from(*number)),
        Bson::Int64(number) => Some(*number as f64),
        Bson::Double(number) => Some(*number),
        _ => None,
    }
}

async fn operations(client: &mut Client, all: bool) -> Result<Vec<Document>> {
    let stage = doc! { "$currentOp": { "allUsers": all, "idleSessions": true } };
    let command = doc! { "aggregate": 1, "pipeline": [stage], "cursor": {} };
    let (mut cursor, mut found) = opened(client.ask("admin", command).await?)?;
    while cursor.id != 0 {
        found.extend(client.more(&mut cursor, 1000).await?);
    }
    Ok(found)
}

/// Without what the drivers and the servers add.
fn written(command: &Document, op: &str, place: &str) -> String {
    let mut command = command.clone();
    for name in NOISE {
        command.remove(name);
    }
    match command.is_empty() {
        true => format!("{op} {place}"),
        false => code(&Bson::Document(command)),
    }
}

/// What a client asked, or `None`: servers also work for themselves, drivers always leave a `hello`
/// open, replicas read the log, and the operation that reads this list is in it.
fn running(operation: &Document) -> Option<Running> {
    let client = text(operation, "client").or_else(|| text(operation, "client_s"))?;
    let first = operation.get_array("effectiveUsers").ok();
    let user = first.and_then(|users| users.first()?.as_document());
    let user = user.and_then(|user| text(user, "user"));
    if user.as_deref() == Some("__system") {
        return None;
    }
    let open = number(operation, &["transaction", "timeOpenMicros"]).map(|time| time / 1e6);
    let mut found = Running {
        user,
        database: text(operation, "ns").and_then(|place| Some(place.split_once('.')?.0.to_owned())),
        application: text(operation, "appName"),
        client: Some(client),
        transaction: open,
        ..Running::default()
    };
    if text(operation, "type").as_deref() == Some("idleSession") {
        // Most idle sessions are leftovers. An open transaction keeps its locks.
        open?;
        let inactive = number(operation, &["transaction", "timeInactiveMicros"]);
        let session = operation
            .get_document("lsid")
            .ok()
            .and_then(|session| session.get("id"));
        found.id = session.map(code)?;
        found.state = State::Open;
        found.seconds = inactive.map(|time| time / 1e6);
        return Some(found);
    }
    if !operation.get_bool("active").unwrap_or(false) {
        return None;
    }
    let empty = Document::new();
    let command = operation.get_document("command").unwrap_or(&empty);
    // The one that opened the cursor says more than the one that goes on.
    let command = operation
        .get_document("cursor")
        .and_then(|cursor| cursor.get_document("originatingCommand"))
        .unwrap_or(command);
    let name = command.keys().next().cloned().unwrap_or_default();
    let reads_this = command.get_array("pipeline").is_ok_and(|stages| {
        let first = stages.first().and_then(Bson::as_document);
        first.is_some_and(|stage| stage.contains_key("$currentOp"))
    });
    if ["hello", "isMaster", "ismaster"].contains(&&*name)
        || command.contains_key("$oplogQueryData")
        || reads_this
    {
        return None;
    }
    found.id = match operation.get("opid")? {
        // Through a router: its server, then its number.
        Bson::String(id) => id.clone(),
        id => id.to_string(),
    };
    found.state = State::Running;
    found.seconds = number(operation, &["microsecs_running"]).map(|time| time / 1e6);
    let waits = [
        ("waitingForLock", "a lock"),
        ("waitingForFlowControl", "replicas that are late"),
    ];
    let waits = waits
        .iter()
        .find(|(name, _)| operation.get_bool(name).unwrap_or(false));
    found.waits = waits.map(|(_, words)| (*words).into());
    let op = text(operation, "op").unwrap_or_default();
    let place = text(operation, "ns").unwrap_or_default();
    found.statement = Some(written(command, &op, &place));
    found.ends = &[End::Statement];
    Some(found)
}

async fn figures(client: &mut Client) -> Result<Vec<Figure>> {
    let status = client.ask("admin", doc! { "serverStatus": 1 }).await?;
    let read = |name, unit, path: &[&str]| {
        number(&status, path).map(|value| Figure {
            name,
            value,
            limit: None,
            unit,
        })
    };
    let cache = |name| ["wiredTiger", "cache", name];
    let available = number(&status, &["connections", "available"]);
    let connections = read("Connections", Unit::Count, &["connections", "current"]);
    let connections = connections.map(|figure| Figure {
        limit: available.map(|available| available + figure.value),
        ..figure
    });
    let memory = read("Cache", Unit::Bytes, &cache("bytes currently in the cache"));
    let operations = status
        .get_document("opcounters")
        .ok()
        .map(|counters| Figure {
            name: "Operations",
            value: counters
                .keys()
                .filter_map(|name| number(counters, &[name]))
                .sum(),
            limit: None,
            unit: Unit::Total,
        });
    let total = ["globalLock", "currentQueue", "total"];
    Ok([
        connections,
        operations,
        read("Waiting for a lock", Unit::Count, &total),
        memory.map(|figure| Figure {
            limit: number(&status, &cache("maximum bytes configured")),
            ..figure
        }),
        read("Up for", Unit::Seconds, &["uptime"]),
    ]
    .into_iter()
    .flatten()
    .collect())
}

fn member(member: &Document, newest: Option<bson::DateTime>) -> Link {
    let state = text(member, "stateStr").unwrap_or_default();
    let copies = ["PRIMARY", "SECONDARY", "RECOVERING"].contains(&&*state);
    let at = member.get_datetime("optimeDate").ok().filter(|_| copies);
    let late = newest.zip(at).map(|(newest, at)| {
        let late = newest.timestamp_millis() - at.timestamp_millis();
        late.max(0) as f64 / 1000.0
    });
    let lost = number(member, &["health"]) == Some(0.0);
    let own = member.get_bool("self").unwrap_or(false);
    Link {
        name: format!(
            "{}{}",
            text(member, "name").unwrap_or_default(),
            if own { " (this server)" } else { "" }
        ),
        state: Some(state.trim_matches(['(', ')']).to_lowercase()),
        seconds: late.filter(|_| !lost),
        bytes: None,
        problem: lost.then(|| {
            text(member, "lastHeartbeatMessage").unwrap_or_else(|| "It does not answer.".into())
        }),
    }
}

async fn replication(client: &mut Client) -> Result<Replication> {
    let status = match client.ask("admin", doc! { "replSetGetStatus": 1 }).await {
        Err(Error::Server { code, .. }) if code.as_deref() == Some(NO_REPLICATION) => {
            return Ok(Replication {
                role: "This server is in no replica set.".into(),
                links: vec![],
            });
        }
        status => status?,
    };
    let members = status.get_array("members").into_iter().flatten();
    let members: Vec<_> = members.filter_map(Bson::as_document).collect();
    let dates = members
        .iter()
        .filter_map(|member| member.get_datetime("optimeDate").ok());
    let newest = dates.max().copied();
    Ok(Replication {
        role: format!(
            "Members of the replica set “{}”.",
            text(&status, "set").unwrap_or_default()
        ),
        links: members.iter().map(|one| member(one, newest)).collect(),
    })
}

/// What the profiler of one database wrote: the same operation on the same fields goes together.
async fn profiled(client: &mut Client, database: &str) -> Result<Vec<Heavy>> {
    let first = doc! { "$first": { "$objectToArray": "$command" } };
    let name = doc! { "$let": { "vars": { "first": first }, "in": "$$first.k" } };
    // Renamed in MongoDB 8.
    let shape = doc! { "$ifNull": ["$planCacheShapeHash", "$queryHash"] };
    let day = doc! { "$subtract": ["$$NOW", 86_400_000] };
    let pipeline = [
        doc! { "$match": {
            "ns": { "$ne": format!("{database}.system.profile") },
            "$expr": { "$gte": ["$ts", day] },
        } },
        doc! { "$group": {
            "_id": { "ns": "$ns", "op": "$op", "name": name, "shape": shape },
            "runs": { "$sum": 1 },
            "ms": { "$sum": "$millis" },
            "slowest": { "$max": "$millis" },
            "read": { "$sum": "$docsExamined" },
            "returned": { "$sum": "$nreturned" },
            "user": { "$first": "$user" },
            "command": { "$first": "$command" },
        } },
        doc! { "$sort": { "ms": -1 } },
        doc! { "$limit": HEAVIEST as i32 },
    ];
    let command =
        doc! { "aggregate": "system.profile", "pipeline": pipeline.to_vec(), "cursor": {} };
    let (mut cursor, mut all) = opened(client.ask(database, command).await?)?;
    while cursor.id != 0 {
        all.extend(client.more(&mut cursor, 1000).await?);
    }
    let empty = Document::new();
    let read = all.iter().map(|one| {
        let id = one.get_document("_id").unwrap_or(&empty);
        let [op, place] = ["op", "ns"].map(|name| text(id, name).unwrap_or_default());
        let command = one.get_document("command").unwrap_or(&empty);
        let count = |name| number(one, &[name]);
        Heavy {
            statement: Heavy::cut(&written(command, &op, &place)),
            user: text(one, "user"),
            database: Some(database.into()),
            runs: count("runs").unwrap_or(0.0),
            seconds: count("ms").unwrap_or(0.0) / 1000.0,
            slowest: count("slowest").map(|ms| ms / 1000.0),
            read: count("read"),
            returned: count("returned"),
        }
    });
    Ok(read.collect())
}

pub async fn heaviest(client: &mut Client) -> Result<Heaviest> {
    let mut found = Heaviest::default();
    let databases = client.catalog("admin", Catalog::Databases).await?;
    for database in databases.iter().filter_map(|one| text(one, "name")) {
        // It has no profiler.
        if database == "local" {
            continue;
        }
        let read = profiled(client, &database).await;
        let read = found.part(&database, read)?;
        found.statements.extend(read);
    }
    found.keep_heaviest();
    found.covers =
        "The last 24 hours at most, on the server that answers: what its profiler still holds."
            .into();
    found.notes.push("MongoDB only writes them down in the databases whose profiler is on, and by default only the slow ones. An administrator turns it on, one database at a time, with db.setProfilingLevel(1). Each text is one of those counted together, with its own values.".into());
    Ok(found)
}

pub async fn read(client: &mut Client) -> Result<Activity> {
    let mut found = Activity::default();
    let all = match operations(client, true).await {
        Err(Error::Server { .. }) => {
            found.notes.push("The account only sees its own operations. It takes the role clusterMonitor, or the action inprog, to see the others.".into());
            operations(client, false).await?
        }
        all => all?,
    };
    found.sessions = all.iter().filter_map(running).collect();
    let figures = figures(client).await;
    found.figures = found.part("Figures", figures)?;
    let replication = replication(client).await.map(Some);
    found.replication = found.part("Replication", replication)?;
    Ok(found)
}

fn target(id: &str) -> Bson {
    match id.parse::<i64>() {
        Ok(id) => i32::try_from(id).map_or(Bson::Int64(id), Bson::Int32),
        Err(_) => Bson::String(id.into()),
    }
}

pub fn plan(id: &str) -> Planned {
    let id = match target(id) {
        Bson::String(id) => quoted(&id),
        id => id.to_string(),
    };
    Planned::new(
        format!("db.adminCommand({{ killOp: 1, op: {id} }})"),
        &[
            "The operation stops at its next check, which can take a moment. Outside a transaction, what it already wrote stays.",
        ],
    )
}

pub async fn end(client: &mut Client, id: &str) -> Result<()> {
    let command = doc! { "killOp": 1, "op": target(id) };
    client.run("admin", command).await.map(|_| ())
}
