//! Reads the answer to `EXPLAIN (FORMAT JSON)`.

use rowdeo_core::plan::{Answer, How, Plan, Reads, Step, Way, facts, number, words};
use serde_json::Value;

pub fn ways(statement: &str, measure: bool) -> Vec<Way> {
    vec![if measure {
        Way {
            sql: format!("EXPLAIN (ANALYZE, FORMAT JSON) {statement}"),
            read: |answer| read(answer, true),
        }
    } else {
        Way {
            sql: format!("EXPLAIN (FORMAT JSON) {statement}"),
            read: |answer| read(answer, false),
        }
    }]
}

/// What runs the statement for `EXPLAIN` itself.
const AROUND: [&str; 3] = ["RESULT_COLLECTOR", "EXECUTE", "EXPLAIN_ANALYZE"];

fn read(answer: &Answer, measured: bool) -> Option<Plan> {
    let (json, text) = answer.json()?;
    let mut nodes = json.get("operator").unwrap_or(&json);
    while let Some([node]) = nodes.as_array().map(Vec::as_slice)
        && AROUND.contains(&node.get("name")?.as_str()?)
    {
        nodes = node.get("children")?;
    }
    let steps = nodes.as_array()?.iter();
    let steps: Vec<_> = steps.filter_map(|node| step(node, measured)).collect();
    let time = number(json.pointer("/query/total_time"));
    let whole = time.map(|seconds| ("Total time".into(), format!("{:.3} ms", seconds * 1000.0)));
    let whole = whole.into_iter().collect();
    (!steps.is_empty()).then(|| Plan::new(steps, measured, whole, text))
}

fn step(node: &Value, measured: bool) -> Option<Step> {
    let node = node.as_object()?;
    let extra = node.get("extra_info").and_then(Value::as_object);
    let extra = |name: &str| extra.and_then(|extra| extra.get(name));
    let mut told = node
        .get("extra_info")
        .and_then(Value::as_object)
        .map(|extra| facts(extra, &["Estimated Cardinality", "Table"]))
        .unwrap_or_default();
    let known = [
        "extra_info",
        "children",
        "name",
        "type",
        "timing",
        "intermediate_rows",
        "intermediate_size_bytes",
    ];
    told.extend(facts(node, &known));
    let steps = node.get("children").and_then(Value::as_array);
    let groups = |name: &str| node.get(name).or_else(|| extra(name)).map(words);
    let reads = match (extra("Table"), extra("Type").and_then(Value::as_str)) {
        // It only chooses an index when it runs: an estimate says `Sequential Scan` either way.
        (Some(_), _) if !measured => None,
        (Some(table), Some("Index Scan")) => Reads::new(words(table), How::Index, None),
        (Some(table), Some("Sequential Scan")) => {
            let read = groups("row_groups_scanned").zip(groups("total_row_groups_to_scan"));
            let how = match read {
                Some((read, all)) if read != all => {
                    How::Part(format!("{read} of {all} row groups"))
                }
                _ => How::Table,
            };
            Reads::new(words(table), how, None)
        }
        _ => None,
    };
    Some(Step {
        target: extra("Table").map(words),
        reads,
        estimated: number(extra("Estimated Cardinality")),
        rows: number(node.get("intermediate_rows")),
        facts: told,
        steps: steps
            .into_iter()
            .flatten()
            .filter_map(|node| step(node, measured))
            .collect(),
        // In seconds, without the steps below.
        own: number(node.get("timing")).map(|seconds| seconds * 1000.0),
        ..Step::new(node.get("name").map(words)?.trim())
    })
}
