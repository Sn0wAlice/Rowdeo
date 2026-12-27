//! Reads the answer to `EXPLAIN QUERY PLAN`: the steps, without rows or costs.

use std::collections::HashMap;

use rowdeo_core::plan::{Answer, How, Plan, Reads, Step, Way};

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
        let step = Step {
            reads: reads(detail),
            ..Step::new(detail)
        };
        lines.push((depth, step));
    }
    let steps = rowdeo_core::plan::nest(lines);
    (!steps.is_empty()).then(|| Plan::new(steps, false, vec![], answer.text()))
}

/// `SCAN t`, `SCAN t USING COVERING INDEX i` or `SEARCH t USING INDEX i (a=?)`.
// ponytail: names come without quotes, so one that holds ` USING ` is cut there, in every plan.
fn reads(detail: &str) -> Option<Reads> {
    let (search, rest) = match detail.strip_prefix("SEARCH ") {
        Some(rest) => (true, rest),
        None => (false, detail.strip_prefix("SCAN ")?),
    };
    if rest.contains(" VIRTUAL TABLE ") || rest.contains("CONSTANT ROW") {
        return None;
    }
    let (table, index) = match rest.split_once(" USING ") {
        Some((table, index)) => (table, Some(index)),
        None => (rest, None),
    };
    let index = index.map(|index| {
        let index = index.split(" (").next().unwrap_or(index);
        let named = index.strip_prefix("COVERING INDEX ");
        named
            .or_else(|| index.strip_prefix("INDEX "))
            .unwrap_or(index)
            .to_owned()
    });
    let how = match (search, &index) {
        (true, _) => How::Index,
        (false, Some(_)) => How::WholeIndex,
        (false, None) => How::Table,
    };
    Reads::new(table, how, index)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn says_how_a_table_is_read() {
        let index = |name: &str| Some(name.to_owned());
        for (detail, how, name) in [
            ("SCAN a", How::Table, None),
            ("SCAN a USING COVERING INDEX i", How::WholeIndex, index("i")),
            (
                "SEARCH a USING INDEX i (x=? AND y>?)",
                How::Index,
                index("i"),
            ),
            (
                "SEARCH a USING INTEGER PRIMARY KEY (rowid=?)",
                How::Index,
                index("INTEGER PRIMARY KEY"),
            ),
            ("SEARCH a", How::Index, None),
        ] {
            assert_eq!(reads(detail), Reads::new("a", how, name), "{detail}");
        }
        for detail in [
            "SCAN CONSTANT ROW",
            "SCAN json_each VIRTUAL TABLE INDEX 1:",
            "USE TEMP B-TREE FOR ORDER BY",
        ] {
            assert_eq!(reads(detail), None, "{detail}");
        }
    }
}
