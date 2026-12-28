//! How a server runs a statement, as a tree. The names, the numbers and the details are its own:
//! what is worked out here is only which step takes the largest share of them.

use serde::Serialize;
use serde_json::{Map, Value};

use crate::{Cell, Column, Error, Execution, Result, Values};

/// A plan has a few hundred lines. A server that sends more is not sending a plan.
const MAX_BYTES: usize = 8 << 20;

/// The words of the server, and what they say.
pub type Fact = (String, String);

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Plan {
    /// The statement ran, and the times are real.
    pub measured: bool,
    /// When measured, the server left out what the statement itself writes. Its functions may
    /// still have written.
    pub writes_left_out: bool,
    /// What the shares are of. `None` when the server gives nothing to compare the steps with.
    pub weight: Option<Weight>,
    pub steps: Vec<Step>,
    /// About the whole statement.
    pub facts: Vec<Fact>,
    /// All that the server sent.
    pub text: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Weight {
    /// Estimated, in the unit of the server.
    Cost,
    /// Measured, in milliseconds.
    Time,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Step {
    /// What it does.
    pub name: String,
    /// The table or the index it reads, or how it joins.
    pub target: Option<String>,
    /// Rows that come out each time it runs, as the server guessed.
    pub estimated: Option<f64>,
    /// The same, as counted.
    pub rows: Option<f64>,
    /// How many times it ran.
    pub loops: Option<f64>,
    /// As the server wrote it, the steps below included or not depending on the server.
    pub cost: Option<f64>,
    /// Milliseconds spent in this step alone, all its runs together.
    pub time: Option<f64>,
    /// Of the cost or of the time of all the steps, from 0 to 1.
    pub share: Option<f64>,
    /// No step has a larger share.
    pub heaviest: bool,
    /// How it reads a table. `None` when it reads none, or when the server does not say.
    pub reads: Option<Reads>,
    pub facts: Vec<Fact>,
    pub steps: Vec<Step>,
    /// What this step weighs without those below.
    #[serde(skip)]
    pub own: Option<f64>,
    /// What it weighs with those below, each time it runs.
    #[serde(skip)]
    pub total: Option<f64>,
    /// How many times it is expected to run each time the one above does.
    #[serde(skip)]
    pub repeats: Option<f64>,
}

/// The names are those of the server, which often writes the alias of a table.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Reads {
    pub table: String,
    pub how: How,
    /// The names of the indexes, when there are some.
    pub index: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase", tag = "type", content = "of")]
pub enum How {
    /// Its rows, one after the other. A `LIMIT` may stop it early.
    Table,
    /// The same with the entries of an index.
    WholeIndex,
    /// It looks for some rows with an index.
    Index,
    /// What is left once the server left out what it could: `69 of 85 granules`.
    Part(String),
}

impl Reads {
    pub fn new(table: impl Into<String>, how: How, index: Option<String>) -> Option<Self> {
        let table = table.into();
        Some(Self { table, how, index })
    }
}

impl Plan {
    /// Finds the shares, from what each step weighs alone.
    #[must_use]
    pub fn new(steps: Vec<Step>, measured: bool, facts: Vec<Fact>, text: String) -> Self {
        let mut plan = Self {
            measured,
            writes_left_out: false,
            weight: None,
            steps,
            facts,
            text,
        };
        let (mut sum, mut most) = (0.0, 0.0_f64);
        plan.each(&mut |step| {
            let own = step.own.filter(|own| own.is_finite()).unwrap_or(0.0);
            sum += own;
            most = most.max(own);
        });
        if sum <= 0.0 {
            return plan;
        }
        plan.weight = Some(if measured { Weight::Time } else { Weight::Cost });
        let mut found = false;
        plan.each(&mut |step| {
            step.share = step.own.map(|own| own / sum);
            // The first one only: two that say "the most" would say nothing.
            step.heaviest = !found && step.own == Some(most);
            found |= step.heaviest;
            if measured {
                step.time = step.own;
            }
        });
        plan
    }

    fn each(&mut self, visit: &mut impl FnMut(&mut Step)) {
        let mut left: Vec<&mut Step> = self.steps.iter_mut().rev().collect();
        while let Some(step) = left.pop() {
            visit(step);
            left.extend(step.steps.iter_mut().rev());
        }
    }
}

impl Step {
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            ..Self::default()
        }
    }

    /// For the servers that weigh a step with those below. `most` is what the one above leaves:
    /// a `LIMIT` stops its input early, and an inner loop costs less than its number of runs says.
    pub fn split(&mut self, most: f64) {
        let Some(total) = self.total else {
            for step in &mut self.steps {
                step.split(most);
            }
            return;
        };
        let runs = self.loops.or(self.repeats).unwrap_or(1.0);
        self.settle((total * runs).min(most), total);
    }

    /// `all` is what it weighs in all its runs, and `each` in one.
    fn settle(&mut self, all: f64, each: f64) {
        let runs = if each > 0.0 { all / each } else { 0.0 };
        let mut left = all;
        for step in &mut self.steps {
            let before = left;
            match (step.total, step.loops) {
                // Counted for the whole statement.
                (Some(total), Some(loops)) => {
                    let below = (total * loops).min(left);
                    step.settle(below, total);
                    left -= below;
                }
                (Some(total), None) => {
                    let below = (total * step.repeats.unwrap_or(1.0) * runs).min(left);
                    step.settle(below, total);
                    left -= below;
                }
                (None, _) => {
                    step.split(left);
                    left -= step.weighed();
                }
            }
            left = left.clamp(0.0, before.max(0.0));
        }
        self.own = Some(left);
    }

    fn weighed(&self) -> f64 {
        self.own.unwrap_or(0.0) + self.steps.iter().map(Self::weighed).sum::<f64>()
    }
}

/// One way to ask for a plan.
pub struct Way {
    pub sql: String,
    /// `None` when the answer holds no plan.
    pub read: fn(&Answer) -> Option<Plan>,
}

/// All that came back.
#[derive(Debug, Default)]
pub struct Answer {
    pub columns: Vec<Column>,
    pub rows: Vec<Vec<Cell>>,
}

impl Answer {
    /// Some servers send one text, or one line in each row, and others a table.
    pub fn text(&self) -> String {
        let lines = self.rows.iter().map(|row| {
            let cells = row.iter().map(|cell| cell.as_deref().unwrap_or("NULL"));
            cells.collect::<Vec<_>>().join("\t")
        });
        let names = self.columns.iter().map(|column| &*column.name);
        let header = (self.columns.len() > 1 && !self.rows.is_empty())
            .then(|| names.collect::<Vec<_>>().join("\t"));
        header
            .into_iter()
            .chain(lines)
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// A plan that came as one JSON text, in the last column.
    pub fn json(&self) -> Option<(Value, String)> {
        let lines = self.rows.iter().filter_map(|row| row.last()?.as_deref());
        let text = lines.collect::<Vec<_>>().join("\n");
        Some((serde_json::from_str(&text).ok()?, text))
    }
}

/// Asks in each way until one gives a plan. Without steps, what the server said is still kept.
pub async fn explain(
    execution: &mut dyn Execution,
    ways: &[Way],
    values: &Values,
    measure: bool,
) -> Result<Plan> {
    let mut last = Err(Error::Cancelled);
    // A second way would run the statement again.
    for way in ways.iter().take(if measure { 1 } else { ways.len() }) {
        last = ask(execution, &way.sql, values).await;
        match &last {
            Ok(answer) => {
                if let Some(plan) = (way.read)(answer) {
                    return Ok(plan);
                }
            }
            Err(Error::Server { .. }) => {}
            Err(_) => break,
        }
    }
    Ok(Plan {
        measured: measure,
        text: last?.text(),
        ..Plan::default()
    })
}

async fn ask(execution: &mut dyn Execution, sql: &str, values: &Values) -> Result<Answer> {
    let columns = if values.is_empty() {
        execution.start(sql).await?
    } else {
        execution.start_with(sql, values).await?
    };
    let rows = vec![];
    let mut answer = Answer { columns, rows };
    let mut size = 0;
    loop {
        let batch = execution.next_batch(1000).await?;
        let cells = batch.rows.iter().flatten().flatten();
        size += cells.map(String::len).sum::<usize>();
        answer.rows.extend(batch.rows);
        if size > MAX_BYTES {
            return Err(Error::Unsupported("This plan is too large to show.".into()));
        }
        if batch.done {
            return Ok(answer);
        }
    }
}

/// All the fields of a step but those that `known` holds, and what does not apply to it.
pub fn facts(fields: &Map<String, Value>, known: &[&str]) -> Vec<Fact> {
    let told = fields.iter().filter(|(name, value)| {
        !known.contains(&&***name) && !matches!(value, Value::Null | Value::Bool(false))
    });
    told.map(|(name, value)| (name.clone(), words(value)))
        .filter(|(_, text)| !text.is_empty())
        .collect()
}

/// A value of a plan in JSON, on one line.
pub fn words(value: &Value) -> String {
    match value {
        Value::String(text) => text.split_whitespace().collect::<Vec<_>>().join(" "),
        Value::Array(items) if items.iter().all(|item| !item.is_object()) => {
            items.iter().map(words).collect::<Vec<_>>().join(", ")
        }
        Value::Object(fields) => {
            let fields = fields
                .iter()
                .map(|(name, value)| format!("{name}: {}", words(value)));
            fields.collect::<Vec<_>>().join(", ")
        }
        Value::Array(items) => items.iter().map(words).collect::<Vec<_>>().join("; "),
        other => other.to_string(),
    }
}

/// A number of a plan, which some servers write as a text.
pub fn number(value: Option<&Value>) -> Option<f64> {
    match value? {
        Value::String(text) => text.trim().parse().ok(),
        value => value.as_f64(),
    }
}

/// Puts lines that say how deep they are, from the top one, back into a tree.
pub fn nest(lines: impl IntoIterator<Item = (usize, Step)>) -> Vec<Step> {
    let mut roots = vec![];
    let mut open: Vec<(usize, Step)> = vec![];
    let close = |open: &mut Vec<(usize, Step)>, roots: &mut Vec<Step>| {
        if let Some((_, step)) = open.pop() {
            match open.last_mut() {
                Some((_, parent)) => parent.steps.push(step),
                None => roots.push(step),
            }
        }
    };
    for (depth, step) in lines {
        while open.last().is_some_and(|(last, _)| *last >= depth) {
            close(&mut open, &mut roots);
        }
        open.push((depth, step));
    }
    while !open.is_empty() {
        close(&mut open, &mut roots);
    }
    roots
}

#[cfg(test)]
mod tests {
    use super::*;

    fn step(name: &str, total: f64, steps: Vec<Step>) -> Step {
        Step {
            total: Some(total),
            steps,
            ..Step::new(name)
        }
    }

    fn shares(mut root: Step, measured: bool) -> Vec<(String, i64, bool)> {
        root.split(f64::INFINITY);
        let mut plan = Plan::new(vec![root], measured, vec![], String::new());
        let mut all = vec![];
        plan.each(&mut |step| {
            let share = step.share.unwrap_or(0.0) * 100.0;
            #[allow(clippy::cast_possible_truncation)]
            all.push((step.name.clone(), share.round() as i64, step.heaviest));
        });
        all
    }

    #[test]
    fn a_step_weighs_what_those_below_do_not() {
        let root = step("sort", 100.0, vec![step("scan", 70.0, vec![])]);
        let expected = [("sort".into(), 30, false), ("scan".into(), 70, true)];
        assert_eq!(shares(root, false), expected);
    }

    #[test]
    fn a_limit_stops_what_is_below() {
        let root = step("limit", 2.0, vec![step("scan", 1000.0, vec![])]);
        let expected = [("limit".into(), 0, false), ("scan".into(), 100, true)];
        assert_eq!(shares(root, false), expected);
    }

    #[test]
    fn an_inner_loop_counts_each_time() {
        let inner = Step {
            repeats: Some(100.0),
            ..step("inner", 0.5, vec![step("lookup", 0.4, vec![])])
        };
        let root = step("loop", 100.0, vec![step("outer", 20.0, vec![]), inner]);
        let expected = [
            ("loop".into(), 30, false),
            ("outer".into(), 20, false),
            ("inner".into(), 10, false),
            ("lookup".into(), 40, true),
        ];
        assert_eq!(shares(root, false), expected);

        let times = |loops, step: Step| Step {
            loops: Some(loops),
            ..step
        };
        let lookup = times(100.0, step("lookup", 0.4, vec![]));
        let inner = times(100.0, step("inner", 0.5, vec![lookup]));
        let outer = times(1.0, step("outer", 20.0, vec![]));
        let root = times(1.0, step("loop", 100.0, vec![outer, inner]));
        assert_eq!(shares(root, true), expected);
    }

    #[test]
    fn a_step_without_a_weight_passes_it_on() {
        let bare = Step {
            steps: vec![step("scan", 60.0, vec![])],
            ..Step::new("bare")
        };
        let root = step("sort", 100.0, vec![bare]);
        let expected = [
            ("sort".into(), 40, false),
            ("bare".into(), 0, false),
            ("scan".into(), 60, true),
        ];
        assert_eq!(shares(root, false), expected);
        assert!(shares(Step::new("alone"), false) == [("alone".into(), 0, false)]);
    }

    #[test]
    fn lines_become_a_tree() {
        let lines = [(0, "a"), (4, "b"), (8, "c"), (4, "d"), (0, "e")];
        let roots = nest(lines.map(|(depth, name)| (depth, Step::new(name))));
        let names = |steps: &[Step]| {
            steps
                .iter()
                .map(|step| step.name.clone())
                .collect::<Vec<_>>()
        };
        assert_eq!(names(&roots), ["a", "e"]);
        assert_eq!(names(&roots[0].steps), ["b", "d"]);
        assert_eq!(names(&roots[0].steps[0].steps), ["c"]);
    }
}
