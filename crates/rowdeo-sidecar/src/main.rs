//! Process started by the VS Code extension: JSON-RPC 2.0 on stdio, logs on stderr only.

mod combine;
mod compare;
mod dates;
mod drivers;
mod excel;
mod export;
mod format;
mod import;
mod page;
mod parquet;
mod rpc;
mod server;

#[tokio::main]
async fn main() {
    // Leaves the terminal that VS Code may have been started from: the tools of PostgreSQL would
    // ask for the password there, and never read the one that Rowdeo gives them.
    #[cfg(unix)]
    rustix::process::setsid().ok();
    let result = server::serve(tokio::io::stdin(), tokio::io::stdout(), drivers::all()).await;
    if let Err(error) = &result {
        eprintln!("rowdeo-sidecar: {error}");
    }
    // Returning would wait for tokio's stdin thread, blocked until the extension closes the pipe.
    std::process::exit(i32::from(result.is_err()));
}
