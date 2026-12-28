//! What is in the database: schemas, tables and views, then columns. A data file has no schemas.

use rowdeo_core::{
    Cell, Editing, Error, Node, NodeKind, Relation, Result,
    diagram::{self, Field, Overview},
    layout::layout,
    relations::{self as links, ForeignKey, Identifier},
    size_text,
};

use crate::{connection::Connection, quote, source::Source};

/// The number DuckDB gives to each row of a table.
pub const ROWID: &str = "rowid";

/// A table or a view, with what reading and writing it needs.
#[derive(Default)]
pub struct Table {
    /// Quoted, with its schema.
    pub name: String,
    pub columns: Vec<Column>,
    /// What tells a row from all others, as shown in the grid.
    pub key: Vec<String>,
    /// The table has row numbers, and no column that hides them.
    pub has_rowid: bool,
    /// Without a declared key, they are shown as a first column.
    pub shows_rowid: bool,
    pub computed: Vec<String>,
    pub automatic: Vec<String>,
    /// As DuckDB counts them. `None` for a view.
    pub rows: Option<u64>,
    /// Size of the data file behind it.
    pub bytes: Option<u64>,
    is_table: bool,
}

pub struct Column {
    pub name: String,
    pub type_name: String,
}

impl Table {
    /// SQL for one of its columns. Between quotes, the row number is found too.
    pub fn type_of(&self, name: &str) -> &str {
        let column = self.columns.iter().find(|column| column.name == name);
        column.map_or("BIGINT", |column| &column.type_name)
    }

    pub fn editing(self) -> Editing {
        if !self.is_table {
            return Editing::default();
        }
        Editing {
            insert: true,
            key: self.key,
            automatic: self.automatic,
            all_or_nothing: true,
            types: vec![],
        }
    }
}

pub fn text(cell: &Cell) -> String {
    cell.clone().unwrap_or_default()
}

/// The schemas of the database, or the tables of a data file.
pub async fn root(connection: &Connection, source: &Source) -> Result<Vec<Node>> {
    if source.is_data() {
        return relations(connection, "main").await;
    }
    let sql = "SELECT schema_name FROM duckdb_schemas()
        WHERE database_name = current_database() AND (NOT internal OR schema_name = 'main')
        ORDER BY schema_name <> 'main', schema_name";
    let rows = connection.query(sql, vec![]).await?;
    let nodes = rows.iter().map(|row| Node {
        kind: NodeKind::Schema,
        name: text(&row[0]),
        detail: None,
    });
    Ok(nodes.collect())
}

pub async fn relations(connection: &Connection, schema: &str) -> Result<Vec<Node>> {
    let sql = "SELECT table_name, 'table', estimated_size::VARCHAR FROM duckdb_tables()
            WHERE database_name = current_database() AND schema_name = $1 AND NOT internal
        UNION ALL SELECT view_name, 'view', NULL FROM duckdb_views()
            WHERE database_name = current_database() AND schema_name = $1 AND NOT internal
        ORDER BY 1";
    let rows = connection.query(sql, vec![Some(schema.into())]).await?;
    let nodes = rows.iter().map(|row| Node {
        kind: match row[1].as_deref() {
            Some("view") => NodeKind::View,
            _ => NodeKind::Table,
        },
        name: text(&row[0]),
        detail: size_text(row[2].as_ref().and_then(|rows| rows.parse().ok()), None),
    });
    Ok(nodes.collect())
}

/// Name, type, whether NULL is refused, whether it has a default, whether it is computed.
const COLUMNS: &str = "SELECT column_name, data_type, (NOT is_nullable)::VARCHAR,
        (column_default IS NOT NULL)::VARCHAR, COALESCE(is_generated, false)::VARCHAR
    FROM duckdb_columns()
    WHERE database_name = current_database() AND schema_name = $1 AND table_name = $2
    ORDER BY column_index";

pub async fn columns(connection: &Connection, schema: &str, relation: &str) -> Result<Vec<Node>> {
    let params = vec![Some(schema.into()), Some(relation.into())];
    let rows = connection.query(COLUMNS, params).await?;
    let nodes = rows.iter().map(|row| {
        let not_null = if is(&row[2]) { " not null" } else { "" };
        Node {
            kind: NodeKind::Column,
            name: text(&row[0]),
            detail: Some(format!("{}{not_null}", detail_type(&text(&row[1])))),
        }
    });
    Ok(nodes.collect())
}

/// The editor reads the values of an enum in `enum('a', 'b')`.
fn detail_type(type_name: &str) -> String {
    match type_name.strip_prefix("ENUM(") {
        Some(values) => format!("enum({values}"),
        None => type_name.to_owned(),
    }
}

fn is(cell: &Cell) -> bool {
    cell.as_deref() == Some("true")
}

pub async fn table(
    connection: &Connection,
    source: &Source,
    schema: &str,
    relation: &str,
) -> Result<Table> {
    let params = || vec![Some(schema.to_owned()), Some(relation.to_owned())];
    let sql = "SELECT estimated_size::VARCHAR FROM duckdb_tables()
        WHERE database_name = current_database() AND schema_name = $1 AND table_name = $2";
    let found = connection.query(sql, params()).await?;
    let is_table = !found.is_empty();
    let rows = found.first().and_then(|row| row[0].as_ref()?.parse().ok());
    let found = connection.query(COLUMNS, params()).await?;
    if found.is_empty() {
        return Err(Error::Unsupported(format!(
            "there is no table \"{relation}\" any more"
        )));
    }
    let sql = "SELECT unnest(constraint_column_names) FROM duckdb_constraints()
        WHERE database_name = current_database() AND schema_name = $1 AND table_name = $2
            AND constraint_type = 'PRIMARY KEY'";
    let key = connection.query(sql, params()).await?;
    let mut key: Vec<_> = key.iter().map(|row| text(&row[0])).collect();
    let named = |filter: &dyn Fn(&Vec<Cell>) -> bool| -> Vec<String> {
        let rows = found.iter().filter(|row| filter(row));
        rows.map(|row| text(&row[0])).collect()
    };
    let computed = named(&|row| is(&row[4]));
    let mut automatic = named(&|row| is(&row[4]) || is(&row[3]) && key.contains(&text(&row[0])));
    let columns: Vec<_> = found
        .iter()
        .map(|row| Column {
            name: text(&row[0]),
            type_name: text(&row[1]),
        })
        .collect();
    let has_rowid = is_table && !columns.iter().any(|c| c.name.eq_ignore_ascii_case(ROWID));
    let shows_rowid = has_rowid && key.is_empty();
    if shows_rowid {
        key.push(ROWID.into());
        automatic.push(ROWID.into());
    }
    Ok(Table {
        name: if source.is_data() {
            quote(relation)
        } else {
            format!("{}.{}", quote(schema), quote(relation))
        },
        columns,
        key,
        has_rowid,
        shows_rowid,
        computed,
        automatic,
        rows,
        bytes: source.bytes(),
        is_table,
    })
}

/// What DuckDB writes of a table or a view, and of its indexes: each on one line.
pub async fn definition(
    connection: &Connection,
    schema: &str,
    relation: &str,
) -> Result<Option<String>> {
    let sql = "SELECT sql FROM (
            SELECT 1 AS place, '' AS name, sql FROM duckdb_tables()
                WHERE database_name = current_database() AND schema_name = $1 AND table_name = $2
            UNION ALL SELECT 1, '', sql FROM duckdb_views()
                WHERE database_name = current_database() AND schema_name = $1 AND view_name = $2
            UNION ALL SELECT 2, index_name, sql FROM duckdb_indexes()
                WHERE database_name = current_database() AND schema_name = $1 AND table_name = $2)
        WHERE sql IS NOT NULL ORDER BY place, name";
    let path = [schema, relation].map(|name| Some(name.to_owned()));
    let rows = connection.query(sql, path.into()).await?;
    let statements = rows.iter().map(|row| {
        let sql = text(&row[0]);
        let sql = sql.trim_end().trim_end_matches(';');
        format!("{};\n", layout(sql, crate::DIALECT, false, "    "))
    });
    let statements: Vec<_> = statements.collect();
    Ok((!statements.is_empty()).then(|| statements.join("\n")))
}

/// The declared links between the tables of a schema, which `parent` names.
async fn keys(connection: &Connection, schema: &str, parent: &[String]) -> Result<Vec<ForeignKey>> {
    let sql = "SELECT constraint_index::VARCHAR, table_name, constraint_column_names[i],
            referenced_table, referenced_column_names[i]
        FROM (SELECT *, unnest(range(1, len(constraint_column_names) + 1)) AS i
            FROM duckdb_constraints()
            WHERE database_name = current_database() AND schema_name = $1
                AND constraint_type = 'FOREIGN KEY')
        ORDER BY table_name, constraint_index, i";
    let rows = connection.query(sql, vec![Some(schema.into())]).await?;
    let next_to_it = |table: &Cell| [parent, &[text(table)]].concat();
    Ok(links::foreign_keys(rows.iter().map(|row| {
        let key = ForeignKey {
            from: next_to_it(&row[1]),
            columns: vec![text(&row[2])],
            to: next_to_it(&row[3]),
            others: vec![text(&row[4])],
        };
        (text(&row[0]), key)
    })))
}

pub async fn overview(connection: &Connection, path: &[String]) -> Result<Overview> {
    let [schema] = path else {
        return Err(Error::Unsupported("this is not a schema".into()));
    };
    let sql = "SELECT c.table_name, c.column_name, c.data_type,
            COALESCE(list_contains(k.constraint_column_names, c.column_name), false)::VARCHAR
        FROM duckdb_columns() c
        JOIN duckdb_tables() t ON t.table_oid = c.table_oid AND t.database_oid = c.database_oid
        LEFT JOIN duckdb_constraints() k ON k.table_oid = c.table_oid
            AND k.database_oid = c.database_oid AND k.constraint_type = 'PRIMARY KEY'
        WHERE c.database_name = current_database() AND c.schema_name = $1 AND NOT t.internal
        ORDER BY c.table_name, c.column_index";
    let rows = connection.query(sql, vec![Some(schema.clone())]).await?;
    let rows = rows.iter().map(|row| {
        let field = Field {
            name: text(&row[1]),
            type_name: text(&row[2]),
            key: is(&row[3]),
        };
        (text(&row[0]), field)
    });
    Ok(Overview {
        tables: diagram::tables(path, rows),
        keys: keys(connection, schema, path).await?,
        ..Overview::default()
    })
}

/// The links of the table at `path`. A key never leaves its schema.
pub async fn links(connection: &Connection, path: &[String]) -> Result<Vec<Relation>> {
    let (schema, table) = match path {
        [name] => ("main", name),
        [schema, name] => (&**schema, name),
        _ => return Err(Error::Unsupported("this is not a table".into())),
    };
    let keys = keys(connection, schema, &path[..path.len() - 1]).await?;
    // Views are left out, except the ones that stand for the tables of a data file.
    let sql = "SELECT table_name, column_name, data_type FROM duckdb_columns()
        WHERE database_name = current_database() AND schema_name = $1
            AND lower(column_name) LIKE '%id'
            AND ($3 = 'data' OR table_name = $2
                OR table_name IN (SELECT table_name FROM duckdb_tables()
                    WHERE database_name = current_database() AND schema_name = $1))
        ORDER BY table_name, column_index";
    let source = if path.len() == 1 { "data" } else { "" };
    let params = [schema, table, source].map(|text| Some(text.to_owned()));
    let rows = connection.query(sql, params.into()).await?;
    let identifiers = rows.iter().map(|row| Identifier {
        table: text(&row[0]),
        column: text(&row[1]),
        type_name: text(&row[2]),
    });
    let identifiers: Vec<_> = identifiers.collect();
    Ok(links::relations(path, &keys, &identifiers))
}
