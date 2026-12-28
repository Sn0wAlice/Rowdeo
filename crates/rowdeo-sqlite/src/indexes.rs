//! Reads the indexes of the database. SQLite does not count what it reads.

use rowdeo_core::{
    Result,
    indexes::{Catalog, Counters, Index, Key},
};
use rusqlite::types::Value;

use crate::{Connection, introspect::text};

const TABLES: &str =
    r"t.schema = 'main' AND t.type = 'table' AND t.name NOT LIKE 'sqlite\_%' ESCAPE '\'";

pub async fn read(connection: &mut dyn Connection) -> Result<Catalog> {
    let sql = format!(
        r#"SELECT t.name, i.name, i."unique", i.partial, x.name, x."desc", x.coll
        FROM pragma_table_list t JOIN pragma_index_list(t.name) i
        JOIN pragma_index_xinfo(i.name) x
        WHERE {TABLES} AND x.key = 1 ORDER BY t.name, i.name, x.seqno"#
    );
    let mut indexes: Vec<Index> = vec![];
    for row in connection.query(&sql, vec![]).await? {
        let (path, name) = (vec![text(&row[0])], text(&row[1]));
        let is_yes = |at: usize| row[at] != Value::Integer(0);
        if indexes
            .last()
            .is_none_or(|last| last.path != path || last.name != name)
        {
            indexes.push(Index {
                path,
                name,
                family: (!is_yes(3)).then(|| "btree".into()),
                ordered: true,
                guards: is_yes(2),
                usable: true,
                ..Index::default()
            });
        }
        let is_partial = is_yes(3);
        let index = indexes.last_mut().expect("just pushed");
        // An expression has no name.
        let column = match &row[4] {
            Value::Text(name) => name.clone(),
            _ => {
                index.family = None;
                "(an expression)".into()
            }
        };
        if index.family.is_some() && !is_partial {
            index.leads.push(column.clone());
        }
        let collation = match &*text(&row[6]) {
            "BINARY" | "" => String::new(),
            name => format!(" COLLATE {name}"),
        };
        let order = if is_yes(5) { " DESC" } else { "" };
        index.columns.push(format!("{column}{collation}{order}"));
    }

    // The number of a row needs no index, under the name of its column too.
    let sql = format!(
        r#"SELECT t.name, f.id, c.name, EXISTS (SELECT 1 FROM pragma_table_info(t.name) p
                WHERE p.pk = 1 AND p.name = c.name)
            AND NOT EXISTS (SELECT 1 FROM pragma_index_list(t.name) WHERE origin = 'pk')
        FROM pragma_table_list t JOIN pragma_foreign_key_list(t.name) f
        JOIN pragma_table_xinfo(t.name) c ON c.name = f."from" COLLATE NOCASE
        WHERE {TABLES} ORDER BY t.name, f.id, f.seq"#
    );
    let rows = connection.query(&sql, vec![]).await?;
    let rows = rows.iter().filter(|row| row[3] == Value::Integer(0));
    let keys = rows.map(|row| (vec![text(&row[0])], text(&row[1]), text(&row[2])));
    let mut keys = Key::gather(keys);
    // SQLite does not say their names, only their numbers.
    for key in &mut keys {
        key.name.clear();
    }
    Ok(Catalog {
        indexes,
        keys,
        bare_keys: true,
        counters: Counters::Unknown {
            reason: "SQLite does not count the reads of its indexes.".into(),
        },
    })
}
