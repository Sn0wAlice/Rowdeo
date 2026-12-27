use std::sync::Arc;

use rowdeo_core::Driver;

/// One line per driver: see docs/drivers.md.
#[rustfmt::skip]
pub fn all() -> Vec<Arc<dyn Driver>> {
    vec![
        Arc::new(rowdeo_clickhouse::ClickHouseDriver),
        Arc::new(rowdeo_duckdb::DuckDbDriver),
        Arc::new(rowdeo_mongodb::MongoDriver),
        Arc::new(rowdeo_mysql::MysqlDriver),
        Arc::new(rowdeo_postgres::PostgresDriver),
        Arc::new(rowdeo_sqlite::SqliteDriver),
        Arc::new(rowdeo_sqlserver::SqlServerDriver),
    ]
}
