//! Reads the answer to `EXPLAIN json = 1`. The server estimates neither rows nor costs, and only
//! explains what reads.

use rowdeo_core::plan::{Answer, Plan, Step, Way, facts, words};
use serde_json::Value;

pub fn ways(statement: &str) -> Vec<Way> {
    vec![Way {
        sql: format!("EXPLAIN json = 1, indexes = 1 {statement}"),
        read,
    }]
}

fn read(answer: &Answer) -> Option<Plan> {
    let (json, text) = answer.json()?;
    let steps = json.as_array()?.iter();
    let steps: Vec<_> = steps.filter_map(|plan| step(plan.get("Plan")?)).collect();
    (!steps.is_empty()).then(|| Plan::new(steps, false, vec![], text))
}

fn step(node: &Value) -> Option<Step> {
    let node = node.as_object()?;
    let list = |name| {
        node.get(name)
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
    };
    let mut told = facts(
        node,
        &["Node Type", "Node Id", "Description", "Plans", "Indexes"],
    );
    told.extend(list("Indexes").filter_map(|index| {
        let index = index.as_object()?;
        let name = index.get("Type").map(words).unwrap_or_default();
        let mut parts: Vec<_> = facts(index, &["Type"])
            .into_iter()
            .filter(|(name, _)| !name.starts_with("Initial") && !name.starts_with("Selected"))
            .map(|(name, text)| format!("{name}: {text}"))
            .collect();
        for unit in ["Parts", "Granules"] {
            let count = |when: &str| index.get(&format!("{when} {unit}")).map(words);
            if let (Some(selected), Some(initial)) = (count("Selected"), count("Initial")) {
                parts.push(format!("{unit}: {selected} of {initial}"));
            }
        }
        Some((format!("Index {name}"), parts.join(", ")))
    }));
    Some(Step {
        target: node
            .get("Description")
            .map(words)
            .filter(|text| !text.is_empty()),
        facts: told,
        steps: list("Plans").filter_map(step).collect(),
        ..Step::new(node.get("Node Type").map(words)?)
    })
}
