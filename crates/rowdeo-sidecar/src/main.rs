//! Process started by the VS Code extension: JSON-RPC 2.0 on stdio, logs on stderr only.

mod rpc;
mod server;

use std::sync::Arc;

use rowdeo_clickhouse::ClickHouseDriver;
use rowdeo_core::Driver;
use rowdeo_postgres::PostgresDriver;

#[tokio::main]
async fn main() {
    let drivers: Vec<Arc<dyn Driver>> = vec![Arc::new(PostgresDriver), Arc::new(ClickHouseDriver)];
    let result = server::serve(tokio::io::stdin(), tokio::io::stdout(), drivers).await;
    if let Err(error) = &result {
        eprintln!("rowdeo-sidecar: {error}");
    }
    // Returning would wait for tokio's stdin thread, blocked until the extension closes the pipe.
    std::process::exit(i32::from(result.is_err()));
}
