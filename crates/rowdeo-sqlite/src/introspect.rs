//! What is in the database: tables and views at the root of the tree, then columns.

use rowdeo_core::{
    Editing, Error, Node, NodeKind, Relation, Result,
    diagram::{self, Field, Overview},
    relations::{self, ForeignKey, Identifier},
};
use rusqlite::types::Value;

use crate::{Connection, quote, value, value::Affinity};

/// A table or a view, with what reading and writing it needs.
pub struct Table {
    /// Quoted.
    pub name: String,
    pub columns: Vec<Column>,
    /// What tells a row from all others, as shown in the grid.
    pub key: Vec<String>,
    /// Without a declared key, SQLite's own number for each row, shown as a first column. This is
    /// the name it answers to.
    pub rowid: Option<&'static str>,
    /// Columns made from the others.
    pub computed: Vec<String>,
    /// SQL that sorts it by its storage. Empty for what is not an ordinary table.
    pub order: Vec<String>,
    accepts_rows: bool,
    automatic: Vec<String>,
}

pub struct Column {
    pub name: String,
    /// As declared: often nothing.
    pub type_name: String,
    pub affinity: Affinity,
}

/// The names of the number of a row. Without quotes, unlike those of columns.
const NUMBER: [&str; 3] = ["rowid", "_rowid_", "oid"];

impl Table {
    /// SQL for one of its columns. The row number loses its meaning between quotes.
    pub fn column(&self, name: &str) -> String {
        match self.rowid {
            Some(rowid) if rowid == name => rowid.to_owned(),
            _ => quote(name),
        }
    }

    /// The name of the number that each row has, if they have one.
    pub fn number(&self) -> Option<&'static str> {
        let [only] = &*self.order else {
            return None;
        };
        NUMBER.into_iter().find(|name| name == only)
    }

    pub fn affinity(&self, name: &str) -> Affinity {
        let column = self.columns.iter().find(|column| column.name == name);
        // The row number is an integer.
        column.map_or(Affinity::Number, |column| column.affinity)
    }

    pub fn editing(self) -> Editing {
        if !self.accepts_rows {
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

pub fn text(value: &Value) -> String {
    value::text(value).unwrap_or_default()
}

/// The tables SQLite keeps for itself are left out, and those behind a virtual table.
pub async fn tables(connection: &mut dyn Connection) -> Result<Vec<Node>> {
    let sql = r"SELECT name, type FROM pragma_table_list
        WHERE schema = 'main' AND type <> 'shadow' AND name NOT LIKE 'sqlite\_%' ESCAPE '\'
        ORDER BY name";
    let rows = connection.query(sql, vec![]).await?;
    let nodes = rows.iter().map(|row| Node {
        kind: match &*text(&row[1]) {
            "view" => NodeKind::View,
            _ => NodeKind::Table,
        },
        name: text(&row[0]),
        detail: (text(&row[1]) == "virtual").then(|| "virtual".into()),
    });
    Ok(nodes.collect())
}

/// Hidden columns of virtual tables (1) are left out: `SELECT *` does not return them either.
const COLUMNS: &str = r#"SELECT name, type, "notnull", dflt_value, pk, hidden
    FROM pragma_table_xinfo(?1) WHERE hidden <> 1 ORDER BY cid"#;

pub async fn columns(connection: &mut dyn Connection, relation: &str) -> Result<Vec<Node>> {
    let rows = connection
        .query(COLUMNS, vec![Value::Text(relation.into())])
        .await?;
    let nodes = rows.iter().map(|row| {
        let not_null = (row[2] == Value::Integer(1)).then(|| "not null".to_owned());
        let parts = [Some(text(&row[1])), not_null];
        let parts: Vec<_> = parts
            .into_iter()
            .flatten()
            .filter(|p| !p.is_empty())
            .collect();
        Node {
            kind: NodeKind::Column,
            name: text(&row[0]),
            detail: (!parts.is_empty()).then(|| parts.join(" ")),
        }
    });
    Ok(nodes.collect())
}

/// The text SQLite keeps, as the user wrote it, with that of its indexes and triggers.
pub async fn definition(connection: &mut dyn Connection, relation: &str) -> Result<Option<String>> {
    let sql = "SELECT sql FROM sqlite_schema
        WHERE tbl_name = ?1 AND sql IS NOT NULL
        ORDER BY type NOT IN ('table', 'view'), type, name";
    let name = vec![Value::Text(relation.into())];
    let rows = connection.query(sql, name).await?;
    let statements: Vec<_> = rows.iter().map(|row| text(&row[0])).collect();
    Ok((!statements.is_empty()).then(|| format!("{};\n", statements.join(";\n\n"))))
}

pub async fn table(connection: &mut dyn Connection, relation: &str) -> Result<Table> {
    let name = || vec![Value::Text(relation.into())];
    let sql = "SELECT type, wr, strict FROM pragma_table_list WHERE schema = 'main' AND name = ?1";
    let found = connection.query(sql, name()).await?;
    let Some([kind, without_rowid, strict]) = found.first().map(Vec::as_slice) else {
        return Err(Error::Unsupported(format!(
            "there is no table \"{relation}\" any more"
        )));
    };
    // Rows of a view have no identity, and what a virtual table accepts depends on its module.
    let is_table = text(kind) == "table";
    let (without_rowid, strict) = (
        *without_rowid == Value::Integer(1),
        *strict == Value::Integer(1),
    );

    let rows = connection.query(COLUMNS, name()).await?;
    let mut key = vec![];
    let mut automatic = vec![];
    let mut computed = vec![];
    let mut columns = vec![];
    for row in &rows {
        let name = text(&row[0]);
        if let Value::Integer(place @ 1..) = row[4] {
            key.push((place, name.clone()));
        }
        if row[5] != Value::Integer(0) {
            computed.push(name.clone());
        }
        // Generated, or a key with a default.
        if row[5] != Value::Integer(0) || (row[4] != Value::Integer(0) && row[3] != Value::Null) {
            automatic.push(name.clone());
        }
        columns.push(Column {
            affinity: Affinity::of(&text(&row[1]), strict),
            type_name: text(&row[1]),
            name,
        });
    }
    key.sort();
    let mut key: Vec<_> = key.into_iter().map(|(_, name)| name).collect();

    let mut rowid = None;
    let mut order = vec![];
    if is_table && without_rowid {
        order.extend(key.iter().map(|name| quote(name)));
    } else if is_table {
        // A column of the table may have taken the name.
        let free = |name: &&str| !columns.iter().any(|c| c.name.eq_ignore_ascii_case(name));
        let number = NUMBER.into_iter().find(free);
        order.extend(number.map(str::to_owned));
        if key.is_empty() {
            rowid = number;
            key.extend(rowid.map(str::to_owned));
            automatic.extend(rowid.map(str::to_owned));
        } else if let [only] = &*key {
            // The key is the row number itself when it needs no index of its own.
            let sql = "SELECT 1 FROM pragma_index_list(?1) WHERE origin = 'pk'";
            if connection.query(sql, name()).await?.is_empty() && !automatic.contains(only) {
                automatic.push(only.clone());
            }
        }
    }
    Ok(Table {
        name: quote(relation),
        columns,
        key,
        rowid,
        computed,
        order,
        accepts_rows: is_table,
        automatic,
    })
}

async fn keys(connection: &mut dyn Connection) -> Result<Vec<ForeignKey>> {
    // A key may name a table that is not there, leave out the columns when they are the primary
    // key, and write the names in another case than the table.
    let (from, to) = (
        connection.describes("s.name"),
        connection.describes("t.name"),
    );
    let sql = format!(
        r#"SELECT f.id, s.name, f."from", t.name, c.name
        FROM pragma_table_list s
        JOIN pragma_foreign_key_list(s.name) f
        JOIN pragma_table_list t ON t.schema = 'main' AND t.name = f."table" COLLATE NOCASE
            AND {to}
        LEFT JOIN pragma_table_xinfo(t.name) c ON CASE WHEN f."to" IS NULL
            THEN c.pk = f.seq + 1 ELSE c.name = f."to" COLLATE NOCASE END
        WHERE s.schema = 'main' AND s.type = 'table' AND {from}
        ORDER BY s.name, f.id, f.seq"#
    );
    let rows = connection.query(&sql, vec![]).await?;
    let mut keys = relations::foreign_keys(rows.iter().map(|row| {
        let key = ForeignKey {
            from: vec![text(&row[1])],
            columns: vec![text(&row[2])],
            to: vec![text(&row[3])],
            others: vec![text(&row[4])],
        };
        (text(&row[0]), key)
    }));
    // SQLite accepts a key to columns that do not exist.
    keys.retain(|key| key.others.iter().all(|column| !column.is_empty()));
    Ok(keys)
}

/// `parent` is what the paths of the tables start with.
pub async fn overview(connection: &mut dyn Connection, parent: &[String]) -> Result<Overview> {
    let described = connection.describes("t.name");
    let sql = format!(
        r"SELECT t.name, c.name, c.type, c.pk > 0
        FROM pragma_table_list t JOIN pragma_table_xinfo(t.name) c
        WHERE t.schema = 'main' AND t.type IN ('table', 'virtual')
            AND t.name NOT LIKE 'sqlite\_%' ESCAPE '\' AND {described}
            AND c.hidden <> 1
        ORDER BY t.name, c.cid"
    );
    let rows = connection.query(&sql, vec![]).await?;
    let rows = rows.iter().map(|row| {
        let field = Field {
            name: text(&row[1]),
            type_name: text(&row[2]),
            key: row[3] == Value::Integer(1),
        };
        (text(&row[0]), field)
    });
    let tables = diagram::tables(parent, rows);
    let mut keys = keys(connection).await?;
    for key in &mut keys {
        key.from.splice(0..0, parent.iter().cloned());
        key.to.splice(0..0, parent.iter().cloned());
    }
    Ok(Overview {
        tables,
        keys,
        ..Overview::default()
    })
}

/// The links of a table.
pub async fn relations(connection: &mut dyn Connection, table: &str) -> Result<Vec<Relation>> {
    let keys = keys(connection).await?;
    let described = connection.describes("t.name");
    let sql = format!(
        r"SELECT t.name, c.name, c.type
        FROM pragma_table_list t JOIN pragma_table_xinfo(t.name) c
        WHERE t.schema = 'main' AND (t.type = 'table' OR t.name = ?1)
            AND t.name NOT LIKE 'sqlite\_%' ESCAPE '\' AND {described}
            AND c.hidden <> 1 AND lower(c.name) LIKE '%id'
        ORDER BY t.name, c.cid"
    );
    let rows = connection
        .query(&sql, vec![Value::Text(table.into())])
        .await?;
    let identifiers = rows.iter().map(|row| Identifier {
        table: text(&row[0]),
        column: text(&row[1]),
        type_name: text(&row[2]),
    });
    let identifiers: Vec<_> = identifiers.collect();
    Ok(relations::relations(
        &[table.to_owned()],
        &keys,
        &identifiers,
    ))
}
