//! Reads the plans of MySQL, a text whose lines are indented, of MariaDB, in JSON, and of TiDB, a
//! table.

use rowdeo_core::plan::{Answer, How, Plan, Reads, Step, Way, facts, nest, number, words};
use serde_json::{Map, Value};

pub fn ways(product: &str, statement: &str, measure: bool) -> Vec<Way> {
    let way = |prefix: &str, read| Way {
        sql: format!("{prefix} {statement}"),
        read,
    };
    match (product, measure) {
        ("mysql", true) => vec![way("EXPLAIN ANALYZE", |answer| tree(answer, true))],
        ("mysql", false) => vec![
            way("EXPLAIN FORMAT=TREE", |answer| tree(answer, false)),
            // For UPDATE and DELETE, which have no tree.
            way("EXPLAIN FORMAT=JSON", |answer| json(answer, false)),
        ],
        ("mariadb", true) => vec![way("ANALYZE FORMAT=JSON", |answer| json(answer, true))],
        ("mariadb", false) => vec![way("EXPLAIN FORMAT=JSON", |answer| json(answer, false))],
        ("tidb", false) => vec![way("EXPLAIN FORMAT='row'", table)],
        _ => vec![],
    }
}

/// `-> Name  (cost=1.2 rows=3) (actual time=0.1..0.2 rows=3 loops=1)`, 4 spaces for each level.
fn tree(answer: &Answer, measured: bool) -> Option<Plan> {
    let text = answer.text();
    let mut lines: Vec<(usize, String)> = vec![];
    for line in text.lines() {
        let trimmed = line.trim_start_matches(' ');
        match (trimmed.strip_prefix("-> "), lines.last_mut()) {
            (Some(step), _) => lines.push((line.len() - trimmed.len(), step.to_owned())),
            // A text of the statement that has several lines.
            (None, Some((_, step))) => {
                step.push(' ');
                step.push_str(trimmed);
            }
            (None, None) => {}
        }
    }
    let steps = lines
        .iter()
        .map(|(depth, line)| (*depth, branch(line, measured)));
    let mut steps = nest(steps);
    // An UPDATE or a DELETE of one table.
    steps.retain(|step| !step.name.starts_with("<not executable"));
    for step in &mut steps {
        repeat(step);
        step.split(f64::INFINITY);
    }
    (measured || !steps.is_empty()).then(|| Plan {
        // Tried with every kind of INSERT, REPLACE, UPDATE and DELETE: no row changes, even where
        // the answer gives a time to the step that writes. So this holds for all statements.
        writes_left_out: measured,
        ..Plan::new(steps, measured, vec![], text)
    })
}

fn branch(line: &str, measured: bool) -> Step {
    let (line, never) = match line.strip_suffix(" (never executed)") {
        Some(line) => (line, true),
        None => (line, false),
    };
    let (line, actual) = numbers(line, "(actual time=");
    let (line, guess) = numbers(line, "(cost=");
    let (line, guess) = if guess.is_empty() {
        numbers(line, "(rows=")
    } else {
        (line, guess)
    };
    let find = |numbers: &str, name: &str| {
        let mut numbers = numbers.split(' ').filter_map(|part| part.split_once('='));
        let (_, value) = numbers.find(|(known, _)| *known == name)?;
        // The first row, then all of them.
        value.rsplit("..").next()?.parse::<f64>().ok()
    };
    let cost = find(guess, "cost");
    Step {
        reads: reads(line.trim_end()),
        estimated: find(guess, "rows"),
        cost,
        rows: find(actual, "rows"),
        loops: if never {
            Some(0.0)
        } else {
            find(actual, "loops")
        },
        total: if measured { find(actual, "time") } else { cost },
        ..Step::new(line.trim_end())
    }
}

/// `Table scan on t`, `Covering index scan on t using i` or `Index lookup on t using i (a=1)`.
// ponytail: names come without quotes, so one that holds ` using ` is cut there, in every plan.
fn reads(name: &str) -> Option<Reads> {
    let (kind, rest) = name.split_once(" on ")?;
    let how = match kind {
        "Table scan" => How::Table,
        "Index scan" | "Covering index scan" => How::WholeIndex,
        "Index lookup"
        | "Covering index lookup"
        | "Single-row index lookup"
        | "Single-row covering index lookup"
        | "Multi-range index lookup"
        | "Full-text index search"
        | "Index range scan"
        | "Covering index range scan"
        | "Index skip scan"
        | "Covering index skip scan" => How::Index,
        _ => return None,
    };
    // What the server made itself, such as `<temporary>`, is no table.
    if rest.starts_with('<') {
        return None;
    }
    let (table, index) = match rest.split_once(" using ") {
        Some((table, index)) => (table, Some(index)),
        None => (rest, None),
    };
    let index = index.map(|index| {
        let ends = [" (", " over ", ", with index condition"];
        let end = ends.iter().filter_map(|end| index.find(end)).min();
        index[..end.unwrap_or(index.len())].to_owned()
    });
    Reads::new(table, how, index)
}

/// Cuts the numbers off the end of a line. The rest may hold any text of the statement.
fn numbers<'a>(line: &'a str, opening: &str) -> (&'a str, &'a str) {
    let line = line.trim_end();
    match (line.rfind(opening), line.strip_suffix(')')) {
        (Some(at), Some(open)) if !open[at + 1..].contains(')') => (&line[..at], &open[at + 1..]),
        _ => (line, ""),
    }
}

/// The inner sides of a loop run for each row of the first one.
fn repeat(step: &mut Step) {
    if step.name.starts_with("Nested loop") {
        let outer = step.steps.first().and_then(|first| first.estimated);
        for inner in step.steps.iter_mut().skip(1) {
            inner.repeats = outer;
        }
    }
    step.steps.iter_mut().for_each(repeat);
}

const QUERY: &str = "query block";

fn json(answer: &Answer, measured: bool) -> Option<Plan> {
    let (json, text) = answer.json()?;
    let mut root = block(QUERY, json.get("query_block")?.as_object()?, measured);
    root.split(f64::INFINITY);
    let whole = json.as_object().map(|json| facts(json, &["query_block"]));
    Some(Plan::new(
        vec![root],
        measured,
        whole.unwrap_or_default(),
        text,
    ))
}

fn block(name: &str, fields: &Map<String, Value>, measured: bool) -> Step {
    let get = |name: &str| number(fields.get(name));
    let mut steps = vec![];
    let mut inside = vec![
        "access_type",
        "table_name",
        "rows",
        "r_rows",
        "r_loops",
        "cost",
    ];
    for (name, value) in fields {
        let step = |fields| block(&name.replace('_', " "), fields, measured);
        match value {
            Value::Object(fields) if !["cost_info", "r_engine_stats"].contains(&&**name) => {
                steps.push(step(fields))
            }
            Value::Array(items) if items.iter().any(Value::is_object) => {
                // Its items often are an object with one name, and what it holds.
                let items = items.iter().filter_map(Value::as_object);
                steps.push(Step {
                    steps: items
                        .flat_map(|item| match item.values().all(Value::is_object) {
                            true => block("", item, measured).steps,
                            false => vec![step(item)],
                        })
                        .collect(),
                    ..Step::new(name.replace('_', " "))
                });
            }
            _ => continue,
        }
        inside.push(name);
    }
    let access = fields.get("access_type").map(words);
    let is_table = fields.contains_key("table_name");
    let reads = fields.get("table_name").and_then(|table| {
        let how = match &**access.as_ref()? {
            "ALL" => How::Table,
            "index" => How::WholeIndex,
            "const" | "eq_ref" | "ref" | "ref_or_null" | "range" | "fulltext" | "index_merge"
            | "unique_subquery" | "index_subquery" => How::Index,
            _ => return None,
        };
        Reads::new(words(table), how, fields.get("key").map(words))
    });
    let loops = get("r_loops").filter(|_| measured);
    let all = if !measured {
        get("cost")
    } else if is_table {
        Some(get("r_table_time_ms").unwrap_or(0.0) + get("r_other_time_ms").unwrap_or(0.0))
    } else {
        get("r_total_time_ms")
    };
    // Only the number of a query holds the one of its steps.
    let all = all.map(|own| match name {
        QUERY => own,
        _ => own + weight(&steps),
    });
    Step {
        reads,
        target: fields.get("table_name").map(words),
        estimated: get("rows").or_else(|| get("rows_examined_per_scan")),
        rows: get("r_rows"),
        loops,
        cost: get("cost"),
        facts: facts(fields, &inside),
        steps,
        // The server counts all the runs together.
        total: all.map(|all| match loops {
            Some(loops) if loops > 0.0 => all / loops,
            Some(_) => 0.0,
            None => all,
        }),
        ..Step::new(access.map_or(name.to_owned(), |access| format!("{name} ({access})")))
    }
}

fn weight(steps: &[Step]) -> f64 {
    let weights = steps.iter().map(|step| match step.total {
        Some(total) => total * step.loops.unwrap_or(1.0),
        None => weight(&step.steps),
    });
    weights.sum()
}

/// One row for each step. Its name has the branches of the tree before it, 2 signs for each level.
fn table(answer: &Answer) -> Option<Plan> {
    let at = |name: &str| answer.columns.iter().position(|column| column.name == name);
    let (id, estimated, target) = (at("id")?, at("estRows")?, at("access object"));
    let lines = answer.rows.iter().filter_map(|row| {
        let text = |at: usize| {
            let text = row.get(at)?.as_deref()?;
            (!text.is_empty() && text != "N/A").then_some(text)
        };
        let full = text(id)?;
        let name = full.trim_start_matches([' ', '│', '├', '└', '─']);
        let others = answer.columns.iter().enumerate();
        let others =
            others.filter(|(at, _)| ![Some(id), Some(estimated), target].contains(&Some(*at)));
        let told =
            others.filter_map(|(at, column)| Some((column.name.clone(), text(at)?.to_owned())));
        let step = Step {
            target: target.and_then(text).map(str::to_owned),
            estimated: text(estimated).and_then(|rows| rows.parse().ok()),
            facts: told.collect(),
            ..Step::new(name)
        };
        Some((full.chars().count() - name.chars().count(), step))
    });
    let steps = nest(lines);
    (!steps.is_empty()).then(|| Plan::new(steps, false, vec![], answer.text()))
}

#[cfg(test)]
mod tests {
    use rowdeo_core::{Column, plan::Weight};

    use super::*;

    fn one(text: &str) -> Answer {
        Answer {
            columns: vec![],
            rows: vec![vec![Some(text.into())]],
        }
    }

    fn find<'a>(steps: &'a [Step], name: &str) -> &'a Step {
        fn search<'a>(steps: &'a [Step], name: &str) -> Option<&'a Step> {
            steps
                .iter()
                .find_map(|step| match step.name.starts_with(name) {
                    true => Some(step),
                    false => search(&step.steps, name),
                })
        }
        search(steps, name).unwrap_or_else(|| panic!("no {name} in {steps:#?}"))
    }

    #[test]
    fn reads_the_tree_of_mysql() {
        let text = "\
-> Limit: 3 row(s)  (actual time=9.1..9.2 rows=3 loops=1)
    -> Nested loop inner join  (cost=34.1 rows=248) (actual time=0.5..9 rows=990 loops=1)
        -> Filter: (c.`name` <> '(cost=1) -> x')  (cost=2.75 rows=25) (actual time=0.1..1 rows=100 loops=1)
            -> Table scan on c  (cost=2.75 rows=25) (actual time=0.1..0.9 rows=100 loops=1)
        -> Index lookup on o using k (id=c.id)  (cost=0.3 rows=10) (actual time=542e-6..0.07 rows=9.9 loops=100)
        -> Table scan on z  (cost=0.1 rows=1e+6) (never executed)
";
        let plan = tree(&one(text), true).unwrap();
        assert_eq!(plan.weight, Some(Weight::Time));
        assert_eq!(plan.steps.len(), 1);
        let lookup = find(&plan.steps, "Index lookup");
        assert_eq!(lookup.name, "Index lookup on o using k (id=c.id)");
        assert_eq!((lookup.estimated, lookup.rows), (Some(10.0), Some(9.9)));
        assert_eq!((lookup.loops, lookup.cost), (Some(100.0), Some(0.3)));
        assert!(lookup.heaviest && (lookup.time.unwrap() - 7.0).abs() < 1e-9);
        let never = find(&plan.steps, "Table scan on z");
        assert_eq!((never.loops, never.rows), (Some(0.0), None));
        assert_eq!(never.estimated, Some(1e6));
        assert!(find(&plan.steps, "Limit").estimated.is_none());

        // What MySQL answers for an UPDATE, which it did not run.
        let refused = one("-> <not executable by iterator executor>\n");
        assert!(tree(&refused, false).is_none());
        let refused = tree(&refused, true).unwrap();
        assert!(refused.steps.is_empty() && refused.writes_left_out);
        assert!(plan.writes_left_out);
    }

    #[test]
    fn says_how_a_table_is_read() {
        let index = |name: &str| Some(name.to_owned());
        for (name, how, key) in [
            ("Table scan on a", How::Table, None),
            (
                "Covering index scan on a using k",
                How::WholeIndex,
                index("k"),
            ),
            (
                "Index lookup on a using k (id=c.id), with index condition: (a.x > 1)",
                How::Index,
                index("k"),
            ),
            (
                "Index range scan on a using k over (NULL < x < 5)",
                How::Index,
                index("k"),
            ),
        ] {
            assert_eq!(reads(name), Reads::new("a", how, key), "{name}");
        }
        for name in [
            "Table scan on <temporary>",
            "Filter: (a.x on 5)",
            "Nested loop inner join",
        ] {
            assert_eq!(reads(name), None, "{name}");
        }
    }

    #[test]
    fn a_text_on_several_lines_stays_in_its_step() {
        let text =
            "-> Filter: (a = 'x\n  y')  (cost=1 rows=1)\n    -> Table scan on a  (cost=1 rows=5)\n";
        let plan = tree(&one(text), false).unwrap();
        assert_eq!(plan.steps[0].name, "Filter: (a = 'x y')");
        assert_eq!(plan.steps[0].steps[0].name, "Table scan on a");
    }

    #[test]
    fn reads_the_json_of_mariadb() {
        let text = r#"{"query_optimization": {"r_total_time_ms": 3.0}, "query_block": {
            "select_id": 1, "cost": 0.05, "r_loops": 1, "r_total_time_ms": 14.0,
            "filesort": {"sort_key": "count(0) desc", "r_loops": 1, "r_total_time_ms": 1.0,
              "temporary_table": {"nested_loop": [
                {"table": {"table_name": "o", "access_type": "range", "rows": 46, "r_rows": 990,
                  "r_loops": 1, "cost": 0.01, "r_table_time_ms": 2.0, "r_other_time_ms": 3.0,
                  "r_engine_stats": {"pages_accessed": 15}}},
                {"table": {"table_name": "c", "access_type": "eq_ref", "rows": 1, "r_rows": null,
                  "r_loops": 0, "cost": 0.04}}],
              "subqueries": [{"materialization": {"r_loops": 990, "query_block": {
                "r_loops": 1, "r_total_time_ms": 4.0, "table": {"table_name": "p",
                  "access_type": "ALL", "r_loops": 1, "r_table_time_ms": 1.5}}}}]}}}}"#;
        let plan = json(&one(text), true).unwrap();
        let time = |name| find(&plan.steps, name).time;
        assert_eq!(time("filesort"), Some(1.0));
        assert_eq!(time("table (range)"), Some(5.0));
        assert_eq!(time("table (ALL)"), Some(1.5));
        // 14, without the sort, the tables and the other query.
        assert_eq!(time("query block"), Some(4.0));
        let range = find(&plan.steps, "table (range)");
        assert_eq!(range.target.as_deref(), Some("o"));
        assert!(range.heaviest);
        assert_eq!(range.reads, Reads::new("o", How::Index, None));
        let all = find(&plan.steps, "table (ALL)");
        assert_eq!(all.reads, Reads::new("p", How::Table, None));
        let stats = ("r_engine_stats".into(), "pages_accessed: 15".into());
        assert!(range.facts.contains(&stats));
        assert_eq!(find(&plan.steps, "table (eq_ref)").loops, Some(0.0));
        assert_eq!(plan.facts[0].0, "query_optimization");
        assert!(json(&one("{}"), false).is_none());
    }

    #[test]
    fn reads_the_table_of_tidb() {
        let columns = ["id", "estRows", "task", "access object", "operator info"];
        let row = |row: [&str; 5]| row.map(|cell| Some(cell.to_owned())).to_vec();
        let answer = Answer {
            columns: columns
                .map(|name| Column {
                    name: name.into(),
                    type_name: String::new(),
                })
                .into(),
            rows: vec![
                row(["Insert_1", "N/A", "root", "", "N/A"]),
                row(["├─TableReader_8", "33.3", "root", "", "data:T_7"]),
                row(["│ └─T_7", "33.3", "cop[tikv]", "table:o", "stats:pseudo"]),
                row(["└─Check_9", "0.00", "root", "table:c", ""]),
            ],
        };
        let plan = table(&answer).unwrap();
        let insert = &plan.steps[0];
        assert_eq!((insert.steps.len(), insert.estimated), (2, None));
        let scan = &insert.steps[0].steps[0];
        assert_eq!(
            (&*scan.name, scan.target.as_deref()),
            ("T_7", Some("table:o"))
        );
        assert_eq!(plan.weight, None);
        assert!(plan.text.starts_with("id\testRows\ttask"));
    }
}
