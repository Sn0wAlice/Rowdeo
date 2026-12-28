//! Catalog queries behind the tree view: database > tables and views > columns.

use rowdeo_core::{
    Cell, Editing, Error, Node, NodeKind, Relation, Result,
    diagram::{self, Field as Drawn, Overview},
    relations::{self, ForeignKey, Identifier},
    size_text,
};

use crate::client::Client;

/// In lower case.
const SYSTEM_DATABASES: [&str; 9] = [
    "__internal_schema",
    "_statistics_",
    "cluster",
    "information_schema",
    "memsql",
    "metrics_schema",
    "mysql",
    "performance_schema",
    "sys",
];

/// Text of a value that is never NULL.
fn text(cell: Option<&mut Cell>) -> String {
    cell.and_then(Option::take).unwrap_or_default()
}

/// Those of the server itself are left out.
pub async fn databases(client: &mut Client) -> Result<Vec<Node>> {
    let sql = "SELECT SCHEMA_NAME FROM information_schema.SCHEMATA ORDER BY SCHEMA_NAME";
    let (rows, _) = client.run(sql, &[]).await?;
    let names = rows.into_iter().map(|mut row| text(row.get_mut(0)));
    Ok(names
        .filter(|name| !SYSTEM_DATABASES.contains(&&*name.to_lowercase()))
        .map(|name| Node {
            kind: NodeKind::Database,
            name,
            detail: None,
        })
        .collect())
}

/// The number of rows is the server's estimate.
pub async fn tables(client: &mut Client, database: &str) -> Result<Vec<Node>> {
    let sql = "SELECT TABLE_NAME, TABLE_TYPE, TABLE_ROWS, DATA_LENGTH + COALESCE(INDEX_LENGTH, 0)
        FROM information_schema.TABLES
        WHERE TABLE_SCHEMA = ?
        ORDER BY TABLE_NAME";
    let (rows, _) = client.run(sql, &[Some(database.into())]).await?;
    let nodes = rows.into_iter().map(|mut row| {
        let number = |cell: &Cell| cell.as_ref()?.parse().ok();
        let view = row[1].as_deref().is_some_and(|kind| kind.contains("VIEW"));
        Node {
            kind: if view {
                NodeKind::View
            } else {
                NodeKind::Table
            },
            detail: (!view)
                .then(|| size_text(number(&row[2]), number(&row[3])))
                .flatten(),
            name: text(row.get_mut(0)),
        }
    });
    Ok(nodes.collect())
}

/// A column of a table.
#[derive(Debug, Clone)]
pub struct Field {
    pub name: String,
    /// As in CREATE TABLE.
    pub type_name: String,
    pub nullable: bool,
    /// The server gives it a value by itself.
    automatic: bool,
    /// It counts: 0 may mean the next number.
    pub counter: bool,
    pub has_default: bool,
    /// Doris: no two rows have the same value in all of these.
    pub unique: bool,
}

impl Field {
    /// Nobody else can write it.
    pub fn is_computed(&self) -> bool {
        self.automatic && !self.counter
    }
}

pub async fn fields(client: &mut Client, database: &str, table: &str) -> Result<Vec<Field>> {
    let sql = "SELECT COLUMN_NAME, COLUMN_TYPE, IS_NULLABLE, EXTRA, COLUMN_DEFAULT IS NOT NULL, COLUMN_KEY
        FROM information_schema.COLUMNS
        WHERE TABLE_SCHEMA = ? AND TABLE_NAME = ?
        ORDER BY ORDINAL_POSITION";
    let path = [Some(database.into()), Some(table.into())];
    let (rows, _) = client.run(sql, &path).await?;
    let fields = rows.into_iter().map(|mut row| {
        // Not DEFAULT_GENERATED, which is only a default.
        let extra = text(row.get_mut(3)).to_lowercase();
        let counter = extra.contains("auto_increment");
        let automatic = counter
            || extra == "computed"
            || extra.contains("virtual generated")
            || extra.contains("stored generated");
        Field {
            name: text(row.get_mut(0)),
            // The name that Doris has for it inside.
            type_name: text(row.get_mut(1)).replace("decimalv3", "decimal"),
            nullable: row[2].as_deref() == Some("YES"),
            automatic,
            counter,
            has_default: row[4].as_deref() == Some("1"),
            unique: matches!(row[5].as_deref(), Some("UNI" | "AGG")),
        }
    });
    Ok(fields.collect())
}

pub async fn columns(client: &mut Client, database: &str, table: &str) -> Result<Vec<Node>> {
    let fields = fields(client, database, table).await?;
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
pub async fn primary_key(client: &mut Client, database: &str, table: &str) -> Result<Vec<String>> {
    let sql = "SELECT COLUMN_NAME FROM information_schema.KEY_COLUMN_USAGE
        WHERE TABLE_SCHEMA = ? AND TABLE_NAME = ? AND CONSTRAINT_NAME = 'PRIMARY'
        ORDER BY ORDINAL_POSITION";
    let path = [Some(database.into()), Some(table.into())];
    let (mut rows, _) = client.run(sql, &path).await?;
    if rows.is_empty() {
        // Doris and StarRocks say it elsewhere. Tables of their other models cannot change a row.
        let sql = "SELECT c.COLUMN_NAME FROM information_schema.COLUMNS c
            JOIN information_schema.TABLES t
            ON t.TABLE_SCHEMA = c.TABLE_SCHEMA AND t.TABLE_NAME = c.TABLE_NAME
            WHERE c.TABLE_SCHEMA = ? AND c.TABLE_NAME = ?
            AND (t.ENGINE = 'Doris' AND c.COLUMN_KEY = 'UNI'
                OR t.ENGINE = 'StarRocks' AND c.COLUMN_KEY = 'PRI')
            ORDER BY c.ORDINAL_POSITION";
        (rows, _) = client.run(sql, &path).await?;
    }
    Ok(rows
        .into_iter()
        .map(|mut row| text(row.get_mut(0)))
        .collect())
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Engine {
    /// A failed change can undo the ones before it.
    Transactional,
    Simple,
    Doris,
    /// It cannot bind a value in a statement that writes.
    StarRocks,
}

/// `None` for what is not a table.
pub async fn engine(client: &mut Client, database: &str, table: &str) -> Result<Option<Engine>> {
    let sql = "SELECT t.ENGINE, e.TRANSACTIONS
        FROM information_schema.TABLES t
        LEFT JOIN information_schema.ENGINES e ON e.ENGINE = t.ENGINE
        WHERE t.TABLE_SCHEMA = ? AND t.TABLE_NAME = ? AND t.TABLE_TYPE LIKE '%TABLE'";
    let path = [Some(database.into()), Some(table.into())];
    let (rows, _) = client.run(sql, &path).await?;
    Ok(rows
        .first()
        .map(|row| match (row[0].as_deref(), row[1].as_deref()) {
            (Some("Doris"), _) => Engine::Doris,
            (Some("StarRocks"), _) => Engine::StarRocks,
            // SingleStore says that it has none, but it does.
            (Some("MemSQL"), _) | (_, Some("YES")) => Engine::Transactional,
            _ => Engine::Simple,
        }))
}

/// Tables of StarRocks are left out. So are views, even those the server could write through.
pub async fn editing(client: &mut Client, database: &str, table: &str) -> Result<Editing> {
    let engine = engine(client, database, table).await?;
    if matches!(engine, None | Some(Engine::StarRocks)) {
        return Ok(Editing::default());
    }
    let key = primary_key(client, database, table).await?;
    let automatic = fields(client, database, table).await?.into_iter();
    // Keys with a default too.
    let automatic = automatic
        .filter(|field| field.automatic || field.has_default && key.contains(&field.name))
        .map(|field| field.name)
        .collect();
    Ok(Editing {
        insert: true,
        key,
        automatic,
        all_or_nothing: engine == Some(Engine::Transactional),
        types: vec![],
    })
}

/// The declared links of a database: from its tables, and to them.
async fn keys(client: &mut Client, database: &str) -> Result<Vec<ForeignKey>> {
    let database = || Some(database.to_owned());
    let sql = "SELECT CONSTRAINT_NAME, TABLE_SCHEMA, TABLE_NAME, COLUMN_NAME,
            REFERENCED_TABLE_SCHEMA, REFERENCED_TABLE_NAME, REFERENCED_COLUMN_NAME
        FROM information_schema.KEY_COLUMN_USAGE
        WHERE REFERENCED_TABLE_NAME IS NOT NULL
            AND (TABLE_SCHEMA = ? OR REFERENCED_TABLE_SCHEMA = ?)
        ORDER BY TABLE_SCHEMA, TABLE_NAME, CONSTRAINT_NAME, ORDINAL_POSITION";
    let (rows, _) = client.run(sql, &[database(), database()]).await?;
    Ok(relations::foreign_keys(rows.into_iter().map(|mut row| {
        let mut next = |i| text(row.get_mut(i));
        let name = next(0);
        let key = ForeignKey {
            from: vec![next(1), next(2)],
            columns: vec![next(3)],
            to: vec![next(4), next(5)],
            others: vec![next(6)],
        };
        (name, key)
    })))
}

pub async fn overview(client: &mut Client, path: &[String]) -> Result<Overview> {
    let [database] = path else {
        return Err(Error::Unsupported("this is not a database".into()));
    };
    // COLUMN_KEY also says PRI for a unique index.
    let sql = "SELECT c.TABLE_NAME, c.COLUMN_NAME, c.COLUMN_TYPE, k.COLUMN_NAME IS NOT NULL
        FROM information_schema.COLUMNS c
        JOIN information_schema.TABLES t
        ON t.TABLE_SCHEMA = c.TABLE_SCHEMA AND t.TABLE_NAME = c.TABLE_NAME
        LEFT JOIN information_schema.KEY_COLUMN_USAGE k
        ON k.TABLE_SCHEMA = c.TABLE_SCHEMA AND k.TABLE_NAME = c.TABLE_NAME
            AND k.COLUMN_NAME = c.COLUMN_NAME AND k.CONSTRAINT_NAME = 'PRIMARY'
        WHERE c.TABLE_SCHEMA = ? AND t.TABLE_TYPE LIKE '%TABLE'
        ORDER BY c.TABLE_NAME, c.ORDINAL_POSITION";
    let (rows, _) = client.run(sql, &[Some(database.clone())]).await?;
    let rows = rows.into_iter().map(|mut row| {
        let field = Drawn {
            name: text(row.get_mut(1)),
            type_name: text(row.get_mut(2)),
            key: row[3].as_deref() == Some("1"),
        };
        (text(row.get_mut(0)), field)
    });
    Ok(Overview {
        tables: diagram::tables(path, rows),
        keys: keys(client, database).await?,
        ..Overview::default()
    })
}

/// The links of the table at `path`: database and name. `declared`: the server has foreign keys.
pub async fn relations(
    client: &mut Client,
    declared: bool,
    path: &[String],
) -> Result<Vec<Relation>> {
    let (database, table) = crate::table_path(path)?;
    let keys = match declared {
        true => keys(client, database).await?,
        false => vec![],
    };
    let sql = "SELECT c.TABLE_NAME, c.COLUMN_NAME, c.COLUMN_TYPE
        FROM information_schema.COLUMNS c
        JOIN information_schema.TABLES t
        ON t.TABLE_SCHEMA = c.TABLE_SCHEMA AND t.TABLE_NAME = c.TABLE_NAME
        WHERE c.TABLE_SCHEMA = ? AND LOWER(c.COLUMN_NAME) LIKE '%id'
            AND (t.TABLE_TYPE LIKE '%TABLE' OR c.TABLE_NAME = ?)
        ORDER BY c.TABLE_NAME, c.ORDINAL_POSITION";
    let (rows, _) = client
        .run(sql, &[Some(database.into()), Some(table.into())])
        .await?;
    let identifiers = rows.into_iter().map(|mut row| Identifier {
        table: text(row.get_mut(0)),
        column: text(row.get_mut(1)),
        type_name: text(row.get_mut(2)),
    });
    let identifiers: Vec<_> = identifiers.collect();
    Ok(relations::relations(path, &keys, &identifiers))
}
