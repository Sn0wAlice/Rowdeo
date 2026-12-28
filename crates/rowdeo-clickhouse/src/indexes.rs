//! Reads the data skipping indexes of a database. There are no foreign keys, and the server does not
//! count what it reads.

use nativeclick::{Client, QueryOptions};
use rowdeo_core::{
    Result,
    indexes::{Catalog, Counters, Index},
};

use crate::introspect::text_pairs;

pub async fn read(client: &Client, database: &str) -> Result<Catalog> {
    let options = QueryOptions::new().param_string("database", database);
    // The server makes some for itself.
    let sql = r"SELECT table, concat(name, '\0', type_full, ' ', toString(granularity), '\0',
            toString(data_compressed_bytes + marks_bytes), '\0', expr)
        FROM system.data_skipping_indices
        WHERE database = {database:String} AND NOT startsWith(name, 'auto_minmax_index_')
        ORDER BY table, name";
    let found = text_pairs(&client.with_options(options), sql).await?;
    let indexes = found.into_iter().filter_map(|(table, index)| {
        let mut parts = index.splitn(4, '\0').map(str::to_owned);
        Some(Index {
            path: vec![database.to_owned(), table],
            name: parts.next()?,
            // Only another one of the same kind skips the same rows.
            family: Some(parts.next()?),
            size: parts.next()?.parse().ok(),
            columns: vec![parts.next()?],
            usable: true,
            ..Index::default()
        })
    });
    Ok(Catalog {
        indexes: indexes.collect(),
        keys: vec![],
        bare_keys: false,
        counters: Counters::Unknown {
            reason: "Rowdeo knows no counter of ClickHouse for its data skipping indexes.".into(),
        },
    })
}
