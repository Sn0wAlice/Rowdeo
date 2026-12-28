//! The tables of a schema and the links between them, read all at once to be drawn. The drivers
//! read the catalog, and `relations` guesses what is not declared.

use std::collections::HashMap;

use serde::Serialize;

use crate::relations::{self, ForeignKey, Identifier};

/// What a driver reads of the tables of a schema. Views are left out.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Overview {
    pub tables: Vec<Table>,
    /// Those of the tables, and those of other schemas that refer to them.
    pub keys: Vec<ForeignKey>,
    /// What to guess from, when the types of the columns do not say enough.
    pub identifiers: Option<Vec<Identifier>>,
    /// Nothing declares the columns: they are those of the first documents.
    pub sampled: bool,
    /// Tables whose columns could not be read.
    pub unread: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Table {
    pub path: Vec<String>,
    pub columns: Vec<Field>,
    /// It is in another schema: only the columns of its links are here.
    pub outside: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Field {
    pub name: String,
    /// Empty when it is not known.
    pub type_name: String,
    /// It is in the primary key.
    pub key: bool,
}

/// `columns` of the table `from` refer to `others` of the table `to`. Both are places in `tables`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Link {
    pub from: usize,
    pub columns: Vec<String>,
    pub to: usize,
    pub others: Vec<String>,
    /// Only the names suggest it. The user always sees it.
    pub guessed: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Diagram {
    pub tables: Vec<Table>,
    pub links: Vec<Link>,
    pub sampled: bool,
    /// Tables whose columns could not be read.
    pub unread: Vec<String>,
}

/// Rows of a catalog, one for each column, make tables. Those of a table follow each other. A table
/// without columns has one row, with an empty name.
pub fn tables(parent: &[String], rows: impl IntoIterator<Item = (String, Field)>) -> Vec<Table> {
    let mut tables: Vec<Table> = vec![];
    for (name, field) in rows {
        let known = tables.last().and_then(|table| table.path.last());
        if known != Some(&name) {
            tables.push(Table {
                path: [parent, &[name]].concat(),
                ..Table::default()
            });
        }
        if let Some(table) = tables.last_mut().filter(|_| !field.name.is_empty()) {
            table.columns.push(field);
        }
    }
    tables
}

fn identifiers_of(tables: &[Table]) -> Vec<Identifier> {
    let found = tables.iter().flat_map(|table| {
        let fields = table.columns.iter();
        let fields = fields.filter(|field| field.name.to_lowercase().ends_with("id"));
        fields.map(|field| Identifier {
            table: table.path.last().cloned().unwrap_or_default(),
            column: field.name.clone(),
            type_name: field.type_name.clone(),
        })
    });
    found.collect()
}

pub fn draw(parent: &[String], overview: Overview) -> Diagram {
    let Overview {
        mut tables,
        keys,
        identifiers,
        sampled,
        unread,
    } = overview;
    let identifiers = identifiers.unwrap_or_else(|| identifiers_of(&tables));
    let guesses = relations::guesses(parent, &keys, &identifiers);
    let mut places: HashMap<_, _> = tables
        .iter()
        .enumerate()
        .map(|(at, table)| (table.path.clone(), at))
        .collect();
    let declared = keys.into_iter().map(|key| (key, false));
    let guessed = guesses.into_iter().map(|key| (key, true));
    let mut links = vec![];
    for (key, guessed) in declared.chain(guessed) {
        let mut end = |path: Vec<String>, columns: &[String]| {
            let at = *places.entry(path.clone()).or_insert_with(|| {
                tables.push(Table {
                    path,
                    columns: vec![],
                    outside: true,
                });
                tables.len() - 1
            });
            let table = &mut tables[at];
            for name in columns.iter().filter(|_| table.outside) {
                if !table.columns.iter().any(|field| field.name == *name) {
                    table.columns.push(Field {
                        name: name.clone(),
                        ..Field::default()
                    });
                }
            }
            at
        };
        links.push(Link {
            from: end(key.from, &key.columns),
            to: end(key.to, &key.others),
            columns: key.columns,
            others: key.others,
            guessed,
        });
    }
    Diagram {
        tables,
        links,
        sampled,
        unread,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn field(name: &str, type_name: &str) -> Field {
        Field {
            name: name.into(),
            type_name: type_name.into(),
            key: name == "id",
        }
    }

    fn path(schema: &str, table: &str) -> Vec<String> {
        vec![schema.into(), table.into()]
    }

    #[test]
    fn links_the_tables_of_a_schema_and_shows_those_outside() {
        let parent = ["shop".to_owned()];
        let rows = [
            ("empty", field("", "")),
            ("orders", field("id", "int")),
            ("orders", field("user_id", "int")),
            ("orders", field("country", "text")),
            ("users", field("id", "bigint")),
        ];
        let tables = tables(&parent, rows.map(|(name, field)| (name.to_owned(), field)));
        assert_eq!(tables.len(), 3);
        assert!(tables[0].columns.is_empty());
        let keys = vec![ForeignKey {
            from: path("shop", "orders"),
            columns: vec!["country".into()],
            to: path("world", "countries"),
            others: vec!["code".into()],
        }];
        let overview = Overview {
            tables,
            keys,
            ..Overview::default()
        };
        let diagram = draw(&parent, overview);
        let outside = &diagram.tables[3];
        assert!(outside.outside && outside.path == path("world", "countries"));
        assert_eq!(outside.columns.len(), 1);
        let ends: Vec<_> = diagram
            .links
            .iter()
            .map(|link| (link.from, link.to, link.guessed))
            .collect();
        assert_eq!(ends, [(1, 3, false), (1, 2, true)]);
    }

    #[test]
    fn a_big_schema_does_not_take_long() {
        let rows = (0..3000).flat_map(|table| {
            let name = format!("t{table:04}");
            let id = (name.clone(), field("id", "int"));
            let other = format!("t{:04}_id", table / 2);
            let links =
                (0..10).map(move |i| (name.clone(), field(&format!("x{i}_{other}"), "int")));
            [id].into_iter().chain(links)
        });
        let overview = Overview {
            tables: tables(&[], rows),
            ..Overview::default()
        };
        let start = std::time::Instant::now();
        draw(&[], overview);
        assert!(start.elapsed().as_secs() < 5);
    }
}
