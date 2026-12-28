//! Reads the answer to `EXPLAIN (FORMAT JSON)`.

use std::collections::HashMap;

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

fn read(answer: &Answer, measured: bool) -> Option<Plan> {
    let (json, text) = answer.json()?;
    // A rule can turn a statement into several.
    let plans = json.as_array()?;
    let steps: Vec<_> = plans
        .iter()
        .filter_map(|plan| {
            let mut root = step(plan.get("Plan")?, measured, None);
            if measured {
                untangle(&mut root, &mut HashMap::new());
            }
            root.split(f64::INFINITY);
            Some(root)
        })
        .collect();
    let whole = plans.iter().filter_map(Value::as_object);
    let whole = whole.flat_map(|plan| facts(plan, &["Plan"])).map(|fact| {
        let unit = if fact.0.ends_with(" Time") { " ms" } else { "" };
        (fact.0, fact.1 + unit)
    });
    (!steps.is_empty()).then(|| Plan::new(steps, measured, whole.collect(), text))
}

/// The time that a `WITH` query took is in its own step, and again in the steps that read it, up to
/// the one that holds both. `left` is what must still be taken out of its readers, by name; gives
/// what was taken out below.
// ponytail: a subquery that runs once (`InitPlan`) is counted twice too, and the plan does not say
// where it was read.
fn untangle(step: &mut Step, left: &mut HashMap<String, f64>) -> HashMap<String, f64> {
    let fact = |step: &Step, wanted: &str| {
        let mut facts = step.facts.iter();
        let found = facts.find(|(name, _)| name == wanted);
        found.map(|(_, text)| text.clone())
    };
    let whole = |step: &Step| step.total.unwrap_or(0.0) * step.loops.unwrap_or(1.0);
    let mut own = vec![];
    for below in &step.steps {
        if let Some(name) = fact(below, "Subplan Name")
            && let Some(name) = name.strip_prefix("CTE ")
        {
            left.insert(name.to_owned(), whole(below));
            own.push(name.to_owned());
        }
    }
    let mut taken: HashMap<String, f64> = HashMap::new();
    for below in &mut step.steps {
        for (name, time) in untangle(below, left) {
            *taken.entry(name).or_default() += time;
        }
    }
    taken.retain(|name, _| !own.contains(name));
    if step.name == "CTE Scan"
        && let Some(name) = fact(step, "CTE Name")
        && let Some(rest) = left.get_mut(&name)
    {
        let time = rest.min(whole(step));
        *rest -= time;
        *taken.entry(name).or_default() += time;
    }
    let time: f64 = taken.values().sum();
    if let (Some(total), Some(loops)) = (&mut step.total, step.loops)
        && loops > 0.0
    {
        *total = (*total - time / loops).max(0.0);
    }
    taken
}

/// Its index, or those that the steps below look in for it.
fn indexes(node: &Value) -> Option<String> {
    let mut names: Vec<String> = vec![];
    let mut left = vec![node];
    while let Some(node) = left.pop() {
        if let Some(name) = node.get("Index Name").map(words)
            && !names.contains(&name)
        {
            names.push(name);
        }
        let below = node.get("Plans").and_then(Value::as_array);
        // A subquery of the condition reads something else.
        left.extend(below.into_iter().flatten().rev().filter(|below| {
            let kind = below.get("Node Type").and_then(Value::as_str);
            kind.is_some_and(|kind| kind.starts_with("Bitmap") && kind != "Bitmap Heap Scan")
        }));
    }
    (!names.is_empty()).then(|| names.join(", "))
}

/// `outer`: the rows of the other side of the loop that this step is inside.
fn step(node: &Value, measured: bool, outer: Option<f64>) -> Step {
    let get = |name| number(node.get(name));
    let text = |name| node.get(name).map(words);
    let kind = text("Node Type").unwrap_or_default();
    let estimated = get("Plan Rows");
    let below = node.get("Plans").and_then(Value::as_array);
    let below = below.map(Vec::as_slice).unwrap_or_default();
    let first = below.first().and_then(|step| number(step.get("Plan Rows")));
    let steps = below.iter().map(|below| {
        let inside = kind == "Nested Loop"
            && below.get("Parent Relationship").and_then(Value::as_str) == Some("Inner");
        step(below, measured, first.filter(|_| inside))
    });
    let relation = text("Relation Name").map(|name| match text("Alias") {
        Some(alias) if alias != name => format!("{name} {alias}"),
        _ => name,
    });
    let others = ["Index Name", "CTE Name", "Function Name", "Subplan Name"];
    let known = [
        "Node Type",
        "Plans",
        "Relation Name",
        "Alias",
        "Plan Rows",
        "Total Cost",
        "Actual Rows",
        "Actual Loops",
        "Actual Total Time",
        "Parent Relationship",
    ];
    let total = if measured {
        get("Actual Total Time")
    } else {
        get("Total Cost")
    };
    // These keep the rows of the first time, so the next ones cost little.
    let keeps = ["Materialize", "Memoize"].contains(&&*kind);
    let reads = match (&*kind, text("Relation Name")) {
        ("Seq Scan" | "Sample Scan", Some(table)) => Reads::new(table, How::Table, None),
        ("Index Scan" | "Index Only Scan" | "Bitmap Heap Scan", Some(table)) => {
            Reads::new(table, How::Index, indexes(node))
        }
        _ => None,
    };
    Step {
        reads,
        target: relation.or_else(|| others.iter().find_map(|name| text(name))),
        estimated,
        rows: get("Actual Rows"),
        loops: get("Actual Loops"),
        cost: get("Total Cost"),
        facts: node
            .as_object()
            .map(|node| facts(node, &known))
            .unwrap_or_default(),
        steps: steps.collect(),
        // ponytail: each worker of a parallel step counts for a run, so its share is a bit high.
        total,
        repeats: outer.filter(|_| !keeps),
        ..Step::new(kind)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plan(json: &str, measured: bool) -> Plan {
        let answer = Answer {
            columns: vec![],
            rows: vec![vec![Some(json.into())]],
        };
        read(&answer, measured).unwrap()
    }

    #[test]
    fn a_with_query_is_counted_once() {
        let plan = plan(
            r#"[{"Plan": {"Node Type": "Hash Join", "Actual Total Time": 10.0, "Actual Loops": 1, "Plans": [
                {"Node Type": "Recursive Union", "Parent Relationship": "InitPlan",
                 "Subplan Name": "CTE t", "Actual Total Time": 6.0, "Actual Loops": 1},
                {"Node Type": "CTE Scan", "CTE Name": "t", "Alias": "a", "Actual Total Time": 1.0, "Actual Loops": 1},
                {"Node Type": "Hash", "Actual Total Time": 7.5, "Actual Loops": 1, "Plans": [
                  {"Node Type": "CTE Scan", "CTE Name": "t", "Actual Total Time": 7.0, "Actual Loops": 1}]}]},
              "Execution Time": 10.5}]"#,
            true,
        );
        let join = &plan.steps[0];
        let times = |steps: &[Step]| steps.iter().map(|step| step.time).collect::<Vec<_>>();
        // 6 ms for the query, taken out of what read it: 1 of the first one, 5 of the other.
        assert_eq!(times(&join.steps), [Some(6.0), Some(0.0), Some(0.5)]);
        assert_eq!(times(&join.steps[2].steps), [Some(2.0)]);
        assert_eq!(join.time, Some(1.5));
        assert!(join.steps[0].heaviest);
        assert_eq!(plan.facts, [("Execution Time".into(), "10.5 ms".into())]);
    }

    #[test]
    fn an_inner_loop_costs_for_each_row() {
        let plan = plan(
            r#"[{"Plan": {"Node Type": "Nested Loop", "Join Type": "Inner", "Total Cost": 100.0, "Plan Rows": 50,
              "Parallel Aware": false, "Plans": [
                {"Node Type": "Seq Scan", "Parent Relationship": "Outer", "Relation Name": "orders",
                 "Alias": "o", "Total Cost": 10.0, "Plan Rows": 50, "Filter": "(id > 1)"},
                {"Node Type": "Index Scan", "Parent Relationship": "Inner", "Relation Name": "customers",
                 "Alias": "customers", "Index Name": "k", "Total Cost": 1.5, "Plan Rows": 1}]}}]"#,
            false,
        );
        let [scan, lookup] = &*plan.steps[0].steps else {
            panic!("two sides");
        };
        assert_eq!(scan.target.as_deref(), Some("orders o"));
        assert_eq!(scan.reads, Reads::new("orders", How::Table, None));
        let index = Some("k".to_owned());
        assert_eq!(lookup.reads, Reads::new("customers", How::Index, index));
        assert_eq!(scan.facts, [("Filter".into(), "(id > 1)".into())]);
        assert_eq!(lookup.target.as_deref(), Some("customers"));
        assert_eq!((lookup.share, lookup.heaviest), (Some(0.75), true));
        assert_eq!(plan.steps[0].facts, [("Join Type".into(), "Inner".into())]);
    }
}
