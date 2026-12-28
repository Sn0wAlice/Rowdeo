//! What the indexes of a schema say of themselves: those that nobody reads, those that repeat
//! another one, and the foreign keys without one. The drivers read the catalog and the counters,
//! and what it means is decided here. It never says that a primary key or a unique index is of no
//! use: they protect the rows.

use std::cmp::Reverse;

use serde::{Deserialize, Serialize};

use crate::{Changes, Editor, Error, Part, PartKind, Result, Session, Work, design::Sorted};

/// An index, as the catalog has it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Index {
    /// Of its table, from the root.
    pub path: Vec<String>,
    pub name: String,
    /// As the user reads them: `a`, `b DESC`, `lower(c)`.
    pub columns: Vec<String>,
    /// The first columns, by which the server finds rows from their values alone. Empty when the
    /// index only holds some of the rows, or cannot do it.
    pub leads: Vec<String>,
    /// Two indexes with the same one and the same columns do the same. `None` when Rowdeo cannot
    /// tell: a part of the rows, expressions, another order than the usual one.
    pub family: Option<String>,
    /// Its first columns can be used without the others.
    pub ordered: bool,
    /// It does more than finding rows: a key, a unique index, the table itself.
    pub guards: bool,
    /// The server uses it. Otherwise it is hidden, disabled, or was never finished.
    pub usable: bool,
    /// In bytes.
    pub size: Option<u64>,
    /// How many times the server read it. `None` when it does not say.
    pub uses: Option<u64>,
    /// When its own counter started, and the last read, as the server writes them.
    pub since: Option<String>,
    pub last: Option<String>,
}

/// After the dates that a driver writes.
pub const UTC: &str = " UTC";

/// A foreign key, on the side of the table that has it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Key {
    /// Of its table, from the root.
    pub path: Vec<String>,
    /// Empty when the database does not say it.
    pub name: String,
    pub columns: Vec<String>,
}

impl Key {
    /// Catalogs have a row for each column of a key: table, key and column. Those of a key follow
    /// each other, in order.
    pub fn gather(rows: impl IntoIterator<Item = (Vec<String>, String, String)>) -> Vec<Self> {
        let mut keys: Vec<Self> = vec![];
        for (path, name, column) in rows {
            match keys.last_mut() {
                Some(key) if key.path == path && key.name == name => key.columns.push(column),
                _ => keys.push(Self {
                    path,
                    name,
                    columns: vec![column],
                }),
            }
        }
        keys
    }
}

/// What the counters are worth.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum Counters {
    Known {
        /// As the server writes it. `None` when it does not say.
        since: Option<String>,
        /// What else to know of this server.
        notes: Vec<String>,
    },
    /// No index can be said unused, and why.
    Unknown { reason: String },
}

/// What a driver read of the tables next to each other.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Catalog {
    pub indexes: Vec<Index>,
    /// Those of these tables. Empty when the server makes their indexes itself.
    pub keys: Vec<Key>,
    /// A foreign key can be without an index: the server does not make them itself.
    pub bare_keys: bool,
    pub counters: Counters,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum Why {
    /// Another one has the same columns, or begins with them.
    Repeats { other: String, columns: Vec<String> },
    /// Nobody read it since the counters started.
    Unused,
    /// A foreign key without an index. `index`: a free name for one.
    Key { index: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Finding {
    pub why: Why,
    /// Of the table.
    pub path: Vec<String>,
    /// Of the index, or of the foreign key.
    pub name: String,
    pub columns: Vec<String>,
    pub size: Option<u64>,
    pub uses: Option<u64>,
    pub since: Option<String>,
    pub last: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Checked {
    /// How many indexes there are.
    pub indexes: usize,
    /// How many of them have no counter, though the others do.
    pub uncounted: usize,
    /// Whether to look for foreign keys without one means something here.
    pub keys: bool,
    pub findings: Vec<Finding>,
    pub counters: Counters,
}

/// Whether `other` finds all that `index` does, and is the one to keep. Of two that do the same,
/// one only is kept, whatever the order in which they are compared.
fn repeats(index: &Index, other: &Index) -> bool {
    let is_comparable = index.path == other.path
        && index.family.is_some()
        && index.family == other.family
        && !index.guards
        && other.usable;
    let does_the_same = if index.ordered {
        other.columns.starts_with(&index.columns)
    } else {
        other.columns == index.columns
    };
    is_comparable && does_the_same && rank(other) > rank(index)
}

/// The best one to keep comes last.
fn rank(index: &Index) -> (usize, bool, Option<u64>, Reverse<&str>) {
    let Index {
        columns,
        guards,
        uses,
        name,
        ..
    } = index;
    (columns.len(), *guards, *uses, Reverse(name))
}

/// Whether the server can find the rows of a foreign key with this index.
fn serves(index: &Index, key: &Key) -> bool {
    let first = index.leads.get(..key.columns.len());
    index.usable
        && index.path == key.path
        && first.is_some_and(|first| key.columns.iter().all(|column| first.contains(column)))
}

pub fn check(catalog: Catalog) -> Checked {
    let Catalog {
        indexes,
        keys,
        bare_keys,
        counters,
    } = catalog;
    let mut findings = vec![];
    for index in indexes.iter().filter(|index| index.usable) {
        let kept = indexes.iter().filter(|other| repeats(index, other));
        let why = if let Some(other) = kept.max_by_key(|other| rank(other)) {
            Why::Repeats {
                other: other.name.clone(),
                columns: other.columns.clone(),
            }
        } else if index.uses == Some(0)
            && !index.guards
            // Without it, the key would have none.
            && !keys.iter().any(|key| serves(index, key))
        {
            Why::Unused
        } else {
            continue;
        };
        findings.push(Finding {
            why,
            path: index.path.clone(),
            name: index.name.clone(),
            columns: index.columns.clone(),
            size: index.size,
            uses: index.uses,
            since: index.since.clone(),
            last: index.last.clone(),
        });
    }
    let mut taken: Vec<_> = indexes.iter().map(|index| index.name.clone()).collect();
    for (at, key) in keys.iter().enumerate() {
        // Two keys may have the same columns: one index is enough.
        let is_again = keys[..at]
            .iter()
            .any(|own| own.path == key.path && own.columns == key.columns);
        if is_again || indexes.iter().any(|index| serves(index, key)) {
            continue;
        }
        let index = free_name(key, &taken);
        taken.push(index.clone());
        findings.push(Finding {
            why: Why::Key { index },
            path: key.path.clone(),
            name: key.name.clone(),
            columns: key.columns.clone(),
            size: None,
            uses: None,
            since: None,
            last: None,
        });
    }
    let is_known = matches!(counters, Counters::Known { .. });
    Checked {
        indexes: indexes.len(),
        uncounted: match is_known {
            true => indexes.iter().filter(|index| index.uses.is_none()).count(),
            false => 0,
        },
        keys: bare_keys,
        findings,
        counters,
    }
}

/// `orders_customer_id_idx`, short enough for every server.
fn free_name(key: &Key, taken: &[String]) -> String {
    let table = key.path.last().map_or("", String::as_str);
    let mut name = format!("{table}_{}", key.columns.join("_"));
    while name.len() > 50 {
        name.pop();
    }
    let names = (1..).map(|number| match number {
        1 => format!("{name}_idx"),
        _ => format!("{name}_idx{number}"),
    });
    // A server may not tell upper case from lower case.
    let is_free = |new: &String| !taken.iter().any(|own| own.eq_ignore_ascii_case(new));
    names.into_iter().find(is_free).unwrap_or_default()
}

/// What to do about a finding.
#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum Fix {
    Drop { name: String },
    Add { name: String, columns: Vec<String> },
}

/// The statements that the form of the table would write for this. Writes nothing.
pub async fn plan(
    session: &dyn Session,
    editor: Option<&Editor>,
    path: &[String],
    fix: Fix,
) -> Result<Work> {
    let methods = editor.map_or(&[][..], |editor| editor.methods);
    let known = session.design(path).await?;
    let mut changes = Changes::default();
    match fix {
        Fix::Drop { name } => {
            let mut parts = known.parts.iter();
            let part = parts
                .find(|part| part.kind == PartKind::Index && !part.unique && part.name == name);
            let part = part.ok_or_else(|| {
                Error::Unsupported(format!(
                    "“{name}” is not an index that Rowdeo can drop: check the indexes again."
                ))
            })?;
            changes.dropped_parts.push(part.clone());
        }
        Fix::Add { name, columns } => {
            let columns = columns.into_iter().map(|name| Sorted {
                name,
                descending: false,
            });
            changes.parts.push(Part {
                name,
                columns: columns.collect(),
                // As the form does for a new index.
                method: methods.first().copied().unwrap_or_default().into(),
                ..Part::new(PartKind::Index)
            });
        }
    }
    session.plan_design(path, &known, &changes, false).await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn strings(names: &[&str]) -> Vec<String> {
        names.iter().map(|name| (*name).to_owned()).collect()
    }

    fn index(name: &str, columns: &[&str]) -> Index {
        Index {
            path: strings(&["t"]),
            name: name.into(),
            columns: strings(columns),
            leads: strings(columns),
            family: Some("btree".into()),
            ordered: true,
            usable: true,
            uses: Some(3),
            ..Index::default()
        }
    }

    fn key(columns: &[&str]) -> Key {
        Key {
            path: strings(&["t"]),
            name: format!("{}_fk", columns.join("_")),
            columns: strings(columns),
        }
    }

    /// Each finding as `name: why`.
    fn found(indexes: Vec<Index>, keys: Vec<Key>) -> Vec<String> {
        let counters = Counters::Known {
            since: None,
            notes: vec![],
        };
        let checked = check(Catalog {
            indexes,
            keys,
            bare_keys: true,
            counters,
        });
        let findings = checked.findings.into_iter();
        let findings = findings.map(|finding| match finding.why {
            Why::Repeats { other, .. } => format!("{}: {other}", finding.name),
            Why::Unused => format!("{}: unused", finding.name),
            Why::Key { index } => format!("{}: needs {index}", finding.name),
        });
        findings.collect()
    }

    #[test]
    fn one_of_those_that_repeat_each_other_stays() {
        let indexes = ["x", "y", "z"].map(|name| index(name, &["a"]));
        assert_eq!(found(indexes.into(), vec![]), ["y: x", "z: x"]);
        // What is read the most, then what begins the same and holds more.
        let read = Index {
            uses: Some(9),
            ..index("z", &["a"])
        };
        assert_eq!(found(vec![index("y", &["a"]), read], vec![]), ["y: z"]);
        let long = vec![
            index("a", &["a"]),
            index("ab", &["a", "b"]),
            index("abc", &["a", "b", "c"]),
        ];
        assert_eq!(found(long, vec![]), ["a: abc", "ab: abc"]);
        let others = vec![
            index("b", &["b"]),
            index("ab", &["a", "b"]),
            index("d", &["a DESC"]),
        ];
        assert!(found(others, vec![]).is_empty());
    }

    #[test]
    fn only_compares_what_does_the_same() {
        let other = |change: fn(&mut Index)| {
            let mut other = index("x", &["a", "b"]);
            change(&mut other);
            found(vec![index("y", &["a"]), other], vec![])
        };
        assert_eq!(other(|_| {}), ["y: x"]);
        assert!(other(|x| x.usable = false).is_empty());
        assert!(other(|x| x.family = None).is_empty());
        assert!(other(|x| x.family = Some("hash".into())).is_empty());
        assert!(other(|x| x.path = strings(&["u"])).is_empty());
        let unordered = [&["a"][..], &["a", "b"]].map(|columns| Index {
            ordered: false,
            ..index(&columns.join("_"), columns)
        });
        assert!(found(unordered.into(), vec![]).is_empty());
    }

    #[test]
    fn a_key_or_a_unique_index_is_never_of_no_use() {
        let guard = |name: &str| Index {
            guards: true,
            uses: Some(0),
            ..index(name, &["a"])
        };
        assert!(found(vec![guard("x"), guard("y")], vec![]).is_empty());
        assert_eq!(
            found(vec![index("w", &["a"]), guard("x")], vec![]),
            ["w: x"]
        );
    }

    #[test]
    fn unused_needs_a_counter_and_no_foreign_key() {
        let unread = |uses| Index {
            uses,
            ..index("x", &["a"])
        };
        assert_eq!(found(vec![unread(Some(0))], vec![]), ["x: unused"]);
        assert!(found(vec![unread(None)], vec![]).is_empty());
        assert!(found(vec![unread(Some(0))], vec![key(&["a"])]).is_empty());
    }

    #[test]
    fn a_foreign_key_needs_its_columns_first() {
        let ab = || vec![index("t_b_idx", &["a", "b", "c"])];
        assert!(found(ab(), vec![key(&["b", "a"])]).is_empty());
        assert!(found(ab(), vec![key(&["a"])]).is_empty());
        // One index is enough for two keys, and its name must be free.
        assert_eq!(
            found(ab(), vec![key(&["b"]), key(&["b"])]),
            ["b_fk: needs t_b_idx2"]
        );
        let partial = Index {
            leads: vec![],
            ..index("x", &["b"])
        };
        assert_eq!(found(vec![partial], vec![key(&["b"])]).len(), 1);
    }
}
