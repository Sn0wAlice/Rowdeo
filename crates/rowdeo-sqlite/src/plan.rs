//! Reads the answer to `EXPLAIN QUERY PLAN`: the steps, without rows or costs.

use std::collections::HashMap;

use rowdeo_core::plan::{Answer, Plan, Step, Way};

pub fn ways(statement: &str) -> Vec<Way> {
    vec![Way {
        sql: format!("EXPLAIN QUERY PLAN {statement}"),
        read,
    }]
}

/// Each row has its number, the one of the row above it, a number without a meaning, and words.
fn read(answer: &Answer) -> Option<Plan> {
    let mut depths: HashMap<&str, usize> = HashMap::new();
    let mut lines = vec![];
    for row in &answer.rows {
        let [Some(id), Some(parent), _, Some(detail)] = &**row else {
            return None;
        };
        let depth = depths.get(&**parent).map_or(0, |above| above + 1);
        depths.insert(id, depth);
        lines.push((depth, Step::new(detail)));
    }
    let steps = rowdeo_core::plan::nest(lines);
    (!steps.is_empty()).then(|| Plan::new(steps, false, vec![], answer.text()))
}
