//! The SELECT of the query builder, from what the user chose on its page. It only goes this way:
//! no SQL is ever read back into the page. The text runs like any query that the user wrote.

use serde::{Deserialize, Serialize};

use crate::{
    Driver, Error, Result, Session,
    filter::{self, Test},
    layout::layout,
    lex::{self, Dialect},
};

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Draft {
    pub tables: Vec<Table>,
    /// What to show. Everything when empty.
    pub columns: Vec<Value>,
    /// The rows must pass them all.
    pub conditions: Vec<Condition>,
    pub sorts: Vec<SortBy>,
    /// `None` for all the rows.
    pub limit: Option<u32>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Table {
    /// Names from the root, as in the tree view.
    pub path: Vec<String>,
    /// With the tables before it. Only the first one has none.
    pub join: Option<Join>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Join {
    /// Also the rows from before that match nothing in this table.
    pub keep_all: bool,
    pub on: Vec<Pair>,
}

/// Columns that must be equal.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Pair {
    /// Of the table that is joined.
    pub here: String,
    /// The other table, by its index.
    pub to: usize,
    pub there: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase", deny_unknown_fields)]
pub enum Value {
    /// How many rows there are.
    Rows,
    Column {
        table: usize,
        column: String,
        /// As soon as there is one, the rows are grouped by the columns that have none.
        summary: Option<Summary>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Summary {
    Count,
    Distinct,
    Sum,
    Average,
    Smallest,
    Largest,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Condition {
    pub table: usize,
    pub column: String,
    pub test: Test,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SortBy {
    pub value: Value,
    pub descending: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Composed {
    pub sql: String,
    /// What the user may not expect of its rows.
    pub notes: Vec<String>,
}

fn refuse<T>(why: impl Into<String>) -> Result<T> {
    Err(Error::Unsupported(why.into()))
}

/// Writes the statement, and runs nothing: only the catalog is read, for the conditions.
pub async fn compose(
    driver: &dyn Driver,
    session: &dyn Session,
    draft: &Draft,
) -> Result<Composed> {
    let mut names = vec![];
    for table in &draft.tables {
        session.reach(&table.path)?;
        names.push(session.target(&table.path).await?.name);
    }
    let writer = Writer::new(driver, draft)?;
    let mut conditions = vec![];
    for Condition {
        table,
        column,
        test,
    } in &draft.conditions
    {
        let path = &writer.table(*table)?.path;
        let sql = filter::condition(driver, session, path, column, test).await?;
        conditions.push(writer.qualified(*table, column, &sql));
    }
    let sql = writer.select(&names, &conditions)?;
    let dialect = driver.dialect();
    Ok(Composed {
        sql: layout(&sql, dialect, driver.headings_are_text(), "    "),
        notes: writer.notes(),
    })
}

struct Writer<'a> {
    driver: &'a dyn Driver,
    draft: &'a Draft,
    /// What each table is called in the statement.
    aliases: Vec<String>,
    grouped: bool,
}

impl<'a> Writer<'a> {
    fn new(driver: &'a dyn Driver, draft: &'a Draft) -> Result<Self> {
        if draft.tables.is_empty() {
            return refuse("choose a table");
        }
        let mut aliases = vec![];
        for table in &draft.tables {
            let name = table.path.last().map_or("", |name| name);
            aliases.push(distinct(name, &aliases));
        }
        let summarizes = |value: &Value| !matches!(value, Value::Column { summary: None, .. });
        Ok(Self {
            driver,
            draft,
            aliases,
            grouped: draft.columns.iter().any(summarizes),
        })
    }

    fn table(&self, index: usize) -> Result<&Table> {
        let found = self.draft.tables.get(index);
        found.ok_or_else(|| Error::Unsupported("this table is not in the query".into()))
    }

    /// Alone and as it is, a table needs no other name. With a summary it does: ClickHouse would
    /// take the heading `sum_price` for the column of that name.
    fn names_tables(&self) -> bool {
        self.aliases.len() > 1 || self.grouped
    }

    fn column(&self, table: usize, column: &str) -> Result<String> {
        self.table(table)?;
        let name = self.driver.quote(column);
        Ok(match self.names_tables() {
            true => format!("{}.{name}", self.driver.quote(&self.aliases[table])),
            false => name,
        })
    }

    /// The drivers write the condition of a column for a table that is alone.
    fn qualified(&self, table: usize, column: &str, condition: &str) -> String {
        if !self.names_tables() {
            return condition.to_owned();
        }
        let table = self.driver.quote(&self.aliases[table]);
        let column = self.driver.quote(column);
        qualify(condition, &table, &column, self.driver.dialect())
    }

    fn value(&self, value: &Value) -> Result<String> {
        let (table, column, summary) = match value {
            Value::Rows => return Ok("COUNT(*)".into()),
            Value::Column {
                table,
                column,
                summary,
            } => (*table, column, summary),
        };
        let column = self.column(table, column)?;
        Ok(match summary {
            None => column,
            Some(Summary::Count) => format!("COUNT({column})"),
            Some(Summary::Distinct) => format!("COUNT(DISTINCT {column})"),
            Some(Summary::Sum) => format!("SUM({column})"),
            Some(Summary::Average) => format!("AVG({column})"),
            Some(Summary::Smallest) => format!("MIN({column})"),
            Some(Summary::Largest) => format!("MAX({column})"),
        })
    }

    /// The values with their headings, when the server would give none or twice the same.
    fn shown(&self) -> Result<Vec<String>> {
        let columns = &self.draft.columns;
        let is_repeated = |name: &str| {
            let same = columns.iter().filter(
                |value| matches!(value, Value::Column { column, summary: None, .. } if column.eq_ignore_ascii_case(name)),
            );
            same.count() > 1
        };
        // Those that keep their own name come first, wherever they are.
        let mut taken: Vec<String> = columns
            .iter()
            .filter_map(|value| match value {
                Value::Column {
                    column,
                    summary: None,
                    ..
                } => Some(column.clone()),
                _ => None,
            })
            .collect();
        let mut shown = vec![];
        for value in columns {
            let sql = self.value(value)?;
            let heading = match value {
                Value::Rows => "rows".to_owned(),
                Value::Column {
                    column,
                    summary: Some(summary),
                    ..
                } => {
                    let word = match summary {
                        Summary::Count => "count",
                        Summary::Distinct => "distinct",
                        Summary::Sum => "sum",
                        Summary::Average => "avg",
                        Summary::Smallest => "min",
                        Summary::Largest => "max",
                    };
                    format!("{word}_{column}")
                }
                Value::Column { table, column, .. } if is_repeated(column) => {
                    format!("{}_{column}", self.aliases[*table])
                }
                Value::Column { .. } => {
                    shown.push(sql);
                    continue;
                }
            };
            let heading = distinct(&heading, &taken);
            shown.push(format!("{sql} AS {}", self.driver.quote(&heading)));
            taken.push(heading);
        }
        Ok(shown)
    }

    /// `names` are the SQL names of the tables.
    fn select(&self, names: &[String], conditions: &[String]) -> Result<String> {
        let Draft {
            tables,
            columns,
            sorts,
            limit,
            ..
        } = self.draft;
        let shown = match columns.is_empty() {
            true => "*".to_owned(),
            false => self.shown()?.join(", "),
        };
        let mut sql = format!("SELECT {shown} FROM ");
        for (index, (table, name)) in tables.iter().zip(names).enumerate() {
            let alias = match self.names_tables() {
                true => format!(" AS {}", self.driver.quote(&self.aliases[index])),
                false => String::new(),
            };
            if index == 0 {
                sql.push_str(&format!("{name}{alias}"));
                continue;
            }
            let Some(join) = table.join.as_ref().filter(|join| !join.on.is_empty()) else {
                return refuse(format!(
                    "choose the columns that join {}",
                    self.aliases[index]
                ));
            };
            let mut on = vec![];
            for Pair { here, to, there } in &join.on {
                if *to >= index {
                    return refuse("a table can only be joined with those that come before it");
                }
                let (here, there) = (self.column(index, here)?, self.column(*to, there)?);
                on.push(format!("{there} = {here}"));
            }
            let kind = if join.keep_all { "LEFT JOIN" } else { "JOIN" };
            sql.push_str(&format!(" {kind} {name}{alias} ON {}", on.join(" AND ")));
        }
        if !conditions.is_empty() {
            sql.push_str(&format!(" WHERE {}", conditions.join(" AND ")));
        }
        if self.grouped {
            let groups = columns
                .iter()
                .filter(|value| matches!(value, Value::Column { summary: None, .. }));
            let groups: Vec<_> = groups
                .map(|group| self.value(group))
                .collect::<Result<_>>()?;
            if !groups.is_empty() {
                sql.push_str(&format!(" GROUP BY {}", groups.join(", ")));
            }
        }
        let mut order = vec![];
        for SortBy { value, descending } in sorts {
            if !columns.is_empty() && !columns.contains(value) {
                return refuse("the rows can only be sorted by a column of the result");
            }
            let direction = if *descending { "DESC" } else { "ASC" };
            order.push(format!("{} {direction}", self.value(value)?));
        }
        if !order.is_empty() {
            sql.push_str(&format!(" ORDER BY {}", order.join(", ")));
        }
        if let Some(limit) = limit {
            sql.push_str(&format!(" LIMIT {limit}"));
        }
        Ok(sql)
    }

    fn notes(&self) -> Vec<String> {
        let mut notes = vec![];
        let tables = self.draft.tables.iter().zip(&self.aliases).enumerate();
        let optional = tables.filter(|(_, (table, _))| {
            let join = table.join.as_ref();
            join.is_some_and(|join| join.keep_all)
        });
        let optional: Vec<_> = optional.map(|(index, (_, alias))| (index, alias)).collect();
        for (index, alias) in &optional {
            let mut own = self.draft.conditions.iter().filter(|c| c.table == *index);
            if own.any(|condition| !matches!(condition.test, Test::Null | Test::Different { .. })) {
                notes.push(format!(
                    "A condition on {alias} also leaves out the rows that match nothing there."
                ));
            }
        }
        if !optional.is_empty() {
            notes.extend(self.driver.unmatched().map(ToOwned::to_owned));
        }
        notes
    }
}

/// `name`, or `name_2` when it is taken: some servers do not tell `A` from `a`.
fn distinct(name: &str, taken: &[String]) -> String {
    let is_free = |name: &str| {
        let name = name.to_lowercase();
        taken.iter().all(|taken| taken.to_lowercase() != name)
    };
    if is_free(name) {
        return name.to_owned();
    }
    let mut others = (2..).map(|number| format!("{name}_{number}"));
    others
        .find(|name| is_free(name))
        .expect("numbers never end")
}

/// Puts the table before each mention of the column. Both are quoted, as the drivers write them.
fn qualify(condition: &str, table: &str, column: &str, dialect: Dialect) -> String {
    lex::tokens(condition, dialect)
        .map(|token| match token.kind {
            lex::Kind::Name if token.text == column => format!("{table}.{column}"),
            _ => token.text.to_owned(),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_the_table_of_a_condition() {
        let dialect = Dialect::default();
        let condition = r#"("a" <> '"a" ''x' OR lower("a") = "b" /* "a" */ OR a IS NULL)"#;
        assert_eq!(
            qualify(condition, r#""t""#, r#""a""#, dialect),
            r#"("t"."a" <> '"a" ''x' OR lower("t"."a") = "b" /* "a" */ OR a IS NULL)"#
        );
    }

    #[test]
    fn gives_each_name_once() {
        let taken = ["Orders", "orders_2"].map(String::from);
        assert_eq!(distinct("orders", &taken), "orders_3");
        assert_eq!(distinct("order", &taken), "order");
    }
}
