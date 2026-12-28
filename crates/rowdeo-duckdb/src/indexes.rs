//! Reads the indexes of a schema. DuckDB makes those of the keys itself, the foreign ones too, and
//! does not count what it reads.

use rowdeo_core::{
    Result,
    indexes::{Catalog, Counters, Index},
};

use crate::{connection::Connection, introspect::text};

pub async fn read(connection: &Connection, schema: &str) -> Result<Catalog> {
    let sql = "SELECT table_name, index_name, expressions, (is_unique OR is_primary)::VARCHAR
            FROM duckdb_indexes()
            WHERE database_name = current_database() AND schema_name = $1
        UNION ALL SELECT table_name, constraint_name, constraint_column_names::VARCHAR, 'true'
            FROM duckdb_constraints()
            WHERE database_name = current_database() AND schema_name = $1
                AND constraint_type IN ('PRIMARY KEY', 'UNIQUE', 'FOREIGN KEY')
        ORDER BY 1, 2";
    let rows = connection.query(sql, vec![Some(schema.into())]).await?;
    let indexes = rows.iter().map(|row| {
        let columns = text(&row[2]);
        let columns = columns.trim_start_matches('[').trim_end_matches(']');
        Index {
            path: vec![schema.to_owned(), text(&row[0])],
            name: text(&row[1]),
            columns: vec![columns.to_owned()],
            // It needs all the columns of an index to use it.
            family: Some("art".into()),
            guards: text(&row[3]) == "true",
            usable: true,
            ..Index::default()
        }
    });
    Ok(Catalog {
        indexes: indexes.collect(),
        keys: vec![],
        bare_keys: false,
        counters: Counters::Unknown {
            reason: "Rowdeo knows no counter of DuckDB for the reads of its indexes.".into(),
        },
    })
}
