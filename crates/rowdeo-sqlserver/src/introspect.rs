//! Catalog queries behind the tree view: database > schemas > tables and views > columns.

use rowdeo_core::{
    Cell, Editing, Error, Node, NodeKind, Relation, Result,
    diagram::{self, Field as Drawn, Overview},
    relations::{self, ForeignKey, Identifier},
    size_text,
};

use crate::{Path, client::Client, quote};

/// Text of a value that is never NULL.
pub fn text(cell: &mut Cell) -> String {
    cell.take().unwrap_or_default()
}

pub fn yes(cell: &Cell) -> bool {
    cell.as_deref() == Some("1")
}

/// Those of the server itself are left out, unless the user chose one.
pub async fn databases(client: &mut Client, location: &[String]) -> Result<Vec<Node>> {
    let sql = "SELECT name FROM sys.databases
        WHERE state = 0 AND HAS_DBACCESS(name) = 1
        AND (name NOT IN ('master', 'tempdb', 'model', 'msdb') OR name = @p1)
        ORDER BY name";
    let rows = client.run(sql, &[location.first().cloned()]).await?;
    Ok(nodes(NodeKind::Database, rows))
}

/// Those of the roles that every database has are left out.
pub async fn schemas(client: &mut Client, database: &str) -> Result<Vec<Node>> {
    let sql = format!(
        "SELECT name FROM {}.sys.schemas
        WHERE schema_id < 16384 AND name NOT IN ('sys', 'INFORMATION_SCHEMA', 'guest')
        ORDER BY name",
        quote(database)
    );
    Ok(nodes(NodeKind::Schema, client.run(&sql, &[]).await?))
}

fn nodes(kind: NodeKind, rows: Vec<Vec<Cell>>) -> Vec<Node> {
    let names = rows.into_iter().flatten().flatten();
    names
        .map(|name| Node {
            kind,
            name,
            detail: None,
        })
        .collect()
}

/// The number of rows is the one the server keeps, which may lag a little.
pub async fn tables(client: &mut Client, database: &str, schema: &str) -> Result<Vec<Node>> {
    let database = quote(database);
    let sql = format!(
        "SELECT o.name, IIF(o.type = 'V', 1, 0), p.row_count, p.bytes
        FROM {database}.sys.objects o
        JOIN {database}.sys.schemas s ON s.schema_id = o.schema_id
        LEFT JOIN ({}) p ON p.object_id = o.object_id
        WHERE s.name = @p1 AND o.type IN ('U', 'V') AND o.is_ms_shipped = 0
        ORDER BY o.name",
        sizes(&database)
    );
    let rows = client.run(&sql, &[Some(schema.into())]).await?;
    let nodes = rows.into_iter().map(|mut row| {
        let view = yes(&row[1]);
        let number = |cell: &Cell| cell.as_ref()?.parse().ok();
        Node {
            kind: if view {
                NodeKind::View
            } else {
                NodeKind::Table
            },
            detail: (!view)
                .then(|| size_text(number(&row[2]), number(&row[3])))
                .flatten(),
            name: text(&mut row[0]),
        }
    });
    Ok(nodes.collect())
}

/// Rows and bytes of each table, indexes included.
fn sizes(database: &str) -> String {
    format!(
        "SELECT p.object_id, SUM(IIF(p.index_id < 2 AND a.type IN (0, 1), p.rows, 0)) AS row_count,
            SUM(a.total_pages) * 8192 AS bytes
        FROM {database}.sys.partitions p
        JOIN {database}.sys.allocation_units a
            ON a.container_id = IIF(a.type = 2, p.partition_id, p.hobt_id)
        GROUP BY p.object_id"
    )
}

/// Whether it is a table and not a view, its rows and its bytes. `None` when there is none.
pub async fn size(
    client: &mut Client,
    path: Path<'_>,
) -> Result<Option<(bool, Option<u64>, Option<u64>)>> {
    let database = quote(path.database);
    let sql = format!(
        "SELECT IIF(o.type = 'U', 1, 0), p.row_count, p.bytes
        FROM {database}.sys.objects o
        JOIN {database}.sys.schemas s ON s.schema_id = o.schema_id
        LEFT JOIN ({}) p ON p.object_id = o.object_id
        WHERE s.name = @p1 AND o.name = @p2 AND o.type IN ('U', 'V')",
        sizes(&database)
    );
    let rows = client.run(&sql, &path.values()).await?;
    let number = |cell: &Cell| cell.as_ref()?.parse().ok();
    Ok(rows
        .first()
        .map(|row| (yes(&row[0]), number(&row[1]), number(&row[2]))))
}

/// A column of a table.
#[derive(Debug, Clone)]
pub struct Field {
    pub name: String,
    /// Of the server, never of the user: an alias is what it stands for.
    pub base: String,
    /// As in CREATE TABLE.
    pub type_name: String,
    pub nullable: bool,
    /// Nobody can write it.
    pub computed: bool,
    has_default: bool,
    /// Of the texts.
    pub collation: Option<String>,
    /// Digits after the point.
    pub scale: u32,
    /// Its type was written in .NET by the user.
    pub foreign: bool,
}

pub async fn fields(client: &mut Client, path: Path<'_>) -> Result<Vec<Field>> {
    let database = quote(path.database);
    // `sysname` is an alias too. `vector` is not one, whatever it is made of.
    let sql = format!(
        "SELECT c.name, IIF(b.name IS NOT NULL AND (t.is_user_defined = 1 OR t.name = 'sysname'), b.name, t.name),
            c.max_length, c.precision, c.scale, c.is_nullable,
            IIF(c.is_identity = 1 OR c.is_computed = 1 OR c.generated_always_type <> 0
                OR c.system_type_id = 189, 1, 0),
            IIF(c.default_object_id <> 0, 1, 0), c.collation_name,
            IIF(t.is_assembly_type = 1 AND t.is_user_defined = 1, 1, 0)
        FROM {database}.sys.columns c
        JOIN {database}.sys.objects o ON o.object_id = c.object_id
        JOIN {database}.sys.schemas s ON s.schema_id = o.schema_id
        JOIN {database}.sys.types t ON t.user_type_id = c.user_type_id
        LEFT JOIN {database}.sys.types b ON b.user_type_id = c.system_type_id
        WHERE s.name = @p1 AND o.name = @p2 AND c.is_hidden = 0
        ORDER BY c.column_id"
    );
    let rows = client.run(&sql, &path.values()).await?;
    let fields = rows.into_iter().map(|mut row| {
        let number = |index: usize| {
            let cell: &Cell = &row[index];
            cell.as_ref()
                .and_then(|text| text.parse::<i32>().ok())
                .unwrap_or(0)
        };
        let (length, precision, scale) = (number(2), number(3), number(4));
        let base = row[1].clone().unwrap_or_default();
        Field {
            type_name: type_name(&base, length, precision, scale),
            nullable: yes(&row[5]),
            computed: yes(&row[6]),
            has_default: yes(&row[7]),
            collation: row[8].take(),
            scale: scale.unsigned_abs(),
            foreign: yes(&row[9]),
            name: text(&mut row[0]),
            base,
        }
    });
    Ok(fields.collect())
}

/// `length` is in bytes, -1 without a limit.
pub fn type_name(base: &str, length: i32, precision: i32, scale: i32) -> String {
    let argument = match base {
        "char" | "varchar" | "binary" | "varbinary" | "nchar" | "nvarchar" if length < 0 => {
            "max".into()
        }
        "char" | "varchar" | "binary" | "varbinary" => length.to_string(),
        "nchar" | "nvarchar" => (length / 2).to_string(),
        "decimal" | "numeric" => format!("{precision}, {scale}"),
        "time" | "datetime2" | "datetimeoffset" => scale.to_string(),
        "vector" => ((length - 8) / 4).to_string(),
        _ => return base.to_owned(),
    };
    format!("{base}({argument})")
}

pub async fn columns(client: &mut Client, path: Path<'_>) -> Result<Vec<Node>> {
    let fields = fields(client, path).await?;
    let nodes = fields.into_iter().map(|field| Node {
        kind: NodeKind::Column,
        name: field.name,
        detail: Some(if field.nullable {
            field.type_name
        } else {
            format!("{} not null", field.type_name)
        }),
    });
    Ok(nodes.collect())
}

/// Names of its columns, in order; empty without a primary key.
pub async fn primary_key(client: &mut Client, path: Path<'_>) -> Result<Vec<String>> {
    let database = quote(path.database);
    let sql = format!(
        "SELECT c.name FROM {database}.sys.indexes i
        JOIN {database}.sys.index_columns k ON k.object_id = i.object_id AND k.index_id = i.index_id
        JOIN {database}.sys.columns c ON c.object_id = k.object_id AND c.column_id = k.column_id
        JOIN {database}.sys.objects o ON o.object_id = i.object_id
        JOIN {database}.sys.schemas s ON s.schema_id = o.schema_id
        WHERE s.name = @p1 AND o.name = @p2 AND i.is_primary_key = 1 AND k.key_ordinal > 0
        ORDER BY k.key_ordinal"
    );
    let rows = client.run(&sql, &path.values()).await?;
    Ok(rows.into_iter().flatten().flatten().collect())
}

/// The declared links of a schema: from its tables, and to them.
async fn keys(client: &mut Client, database: &str, schema: &str) -> Result<Vec<ForeignKey>> {
    let quoted = quote(database);
    let sql = format!(
        "SELECT f.name, s.name, t.name, c.name, rs.name, rt.name, rc.name
        FROM {quoted}.sys.foreign_key_columns k
        JOIN {quoted}.sys.objects f ON f.object_id = k.constraint_object_id
        JOIN {quoted}.sys.objects t ON t.object_id = k.parent_object_id
        JOIN {quoted}.sys.schemas s ON s.schema_id = t.schema_id
        JOIN {quoted}.sys.columns c
            ON c.object_id = k.parent_object_id AND c.column_id = k.parent_column_id
        JOIN {quoted}.sys.objects rt ON rt.object_id = k.referenced_object_id
        JOIN {quoted}.sys.schemas rs ON rs.schema_id = rt.schema_id
        JOIN {quoted}.sys.columns rc
            ON rc.object_id = k.referenced_object_id AND rc.column_id = k.referenced_column_id
        WHERE s.name = @p1 OR rs.name = @p1
        ORDER BY s.name, t.name, f.name, k.constraint_column_id"
    );
    let rows = client.run(&sql, &[Some(schema.into())]).await?;
    Ok(relations::foreign_keys(rows.into_iter().map(|mut row| {
        let mut next = |i: usize| text(&mut row[i]);
        let name = next(0);
        let key = ForeignKey {
            from: vec![database.into(), next(1), next(2)],
            columns: vec![next(3)],
            to: vec![database.into(), next(4), next(5)],
            others: vec![next(6)],
        };
        (name, key)
    })))
}

pub async fn overview(client: &mut Client, path: &[String]) -> Result<Overview> {
    let [database, schema] = path else {
        return Err(Error::Unsupported("this is not a schema".into()));
    };
    let quoted = quote(database);
    let sql = format!(
        "SELECT o.name, c.name, IIF(b.name IS NOT NULL
                AND (t.is_user_defined = 1 OR t.name = 'sysname'), b.name, t.name),
            c.max_length, c.precision, c.scale, IIF(k.column_id IS NULL, 0, 1)
        FROM {quoted}.sys.columns c
        JOIN {quoted}.sys.objects o ON o.object_id = c.object_id
        JOIN {quoted}.sys.schemas s ON s.schema_id = o.schema_id
        JOIN {quoted}.sys.types t ON t.user_type_id = c.user_type_id
        LEFT JOIN {quoted}.sys.types b ON b.user_type_id = c.system_type_id
        LEFT JOIN {quoted}.sys.indexes i ON i.object_id = o.object_id AND i.is_primary_key = 1
        LEFT JOIN {quoted}.sys.index_columns k ON k.object_id = o.object_id
            AND k.index_id = i.index_id AND k.column_id = c.column_id AND k.key_ordinal > 0
        WHERE s.name = @p1 AND o.type = 'U' AND o.is_ms_shipped = 0 AND c.is_hidden = 0
        ORDER BY o.name, c.column_id"
    );
    let rows = client.run(&sql, &[Some(schema.clone())]).await?;
    let rows = rows.into_iter().map(|mut row| {
        let number = |index: usize| {
            let cell = row[index].as_ref();
            cell.and_then(|text| text.parse().ok()).unwrap_or(0)
        };
        let base = row[2].clone().unwrap_or_default();
        let field = Drawn {
            type_name: type_name(&base, number(3), number(4), number(5)),
            key: yes(&row[6]),
            name: text(&mut row[1]),
        };
        (text(&mut row[0]), field)
    });
    Ok(Overview {
        tables: diagram::tables(path, rows),
        keys: keys(client, database, schema).await?,
        ..Overview::default()
    })
}

/// The links of the table at `path`.
pub async fn relations(client: &mut Client, path: &[String]) -> Result<Vec<Relation>> {
    let table = Path::of(path)?;
    let database = quote(table.database);
    let keys = keys(client, table.database, table.schema).await?;
    let sql = format!(
        "SELECT o.name, c.name, COALESCE(b.name, t.name)
        FROM {database}.sys.columns c
        JOIN {database}.sys.objects o ON o.object_id = c.object_id
        JOIN {database}.sys.schemas s ON s.schema_id = o.schema_id
        JOIN {database}.sys.types t ON t.user_type_id = c.user_type_id
        LEFT JOIN {database}.sys.types b ON b.user_type_id = c.system_type_id
        WHERE s.name = @p1 AND LOWER(c.name) LIKE '%id' AND c.is_hidden = 0
            AND (o.type = 'U' OR o.type = 'V' AND o.name = @p2) AND o.is_ms_shipped = 0
        ORDER BY o.name, c.column_id"
    );
    let rows = client.run(&sql, &table.values()).await?;
    let identifiers = rows.into_iter().map(|mut row| Identifier {
        table: text(&mut row[0]),
        column: text(&mut row[1]),
        type_name: text(&mut row[2]),
    });
    let identifiers: Vec<_> = identifiers.collect();
    Ok(relations::relations(path, &keys, &identifiers))
}

/// Views are left out, even those the server could write through.
pub async fn editing(client: &mut Client, path: Path<'_>) -> Result<Editing> {
    if !expect_table(client, path).await? {
        return Ok(Editing::default());
    }
    let key = primary_key(client, path).await?;
    let fields = fields(client, path).await?.into_iter();
    // Keys with a default too.
    let automatic = fields
        .filter(|field| field.computed || field.has_default && key.contains(&field.name))
        .map(|field| field.name)
        .collect();
    Ok(Editing {
        insert: true,
        key,
        automatic,
        all_or_nothing: true,
        types: vec![],
    })
}

/// Whether it is one, and not a view.
pub async fn expect_table(client: &mut Client, path: Path<'_>) -> Result<bool> {
    let size = size(client, path).await?;
    let (table, ..) =
        size.ok_or_else(|| Error::Unsupported("this table is not there any more".into()))?;
    Ok(table)
}

impl Path<'_> {
    pub fn values(&self) -> [Cell; 2] {
        [Some(self.schema.into()), Some(self.table.into())]
    }
}
