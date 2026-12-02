//! The `uhma` command: serves the web application, and exports and imports events as JSON.

use std::io::{Read, Write};
use std::net::SocketAddr;
use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Parser, Subcommand};
use tokio::net::TcpListener;
use uhma::exchange;

#[derive(Parser)]
#[command(version, about)]
struct Cli {
    /// The SQLite database file, created and migrated when missing.
    #[arg(long, env = "UHMA_DATABASE", default_value = "uhma.db", global = true)]
    database: PathBuf,

    /// The address the server listens on.
    #[arg(
        long,
        env = "UHMA_LISTEN",
        default_value = "127.0.0.1:8080",
        global = true
    )]
    listen: SocketAddr,

    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Subcommand)]
enum Command {
    /// Serve the web application, also when no command is given.
    Serve,
    /// Write the event with SLUG as a JSON document to standard output.
    Export { slug: String },
    /// Create an event from a JSON document in FILE, or from standard input when FILE is `-`.
    Import { file: PathBuf },
}

#[tokio::main]
async fn main() -> ExitCode {
    let cli = Cli::parse();
    match run(cli).await {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("uhma: {error}");
            ExitCode::FAILURE
        }
    }
}

async fn run(cli: Cli) -> Result<(), Box<dyn std::error::Error>> {
    let db = uhma::db::open(&cli.database).await?;
    match cli.command.unwrap_or(Command::Serve) {
        Command::Serve => {
            let listener = TcpListener::bind(cli.listen).await?;
            eprintln!("UHMA listening on http://{}", listener.local_addr()?);
            axum::serve(listener, uhma::app(db.clone()))
                .with_graceful_shutdown(shutdown_signal())
                .await?;
        }
        Command::Export { slug } => {
            let document = exchange::export(&db, &slug).await?;
            std::io::stdout().write_all(exchange::to_json(&document).as_bytes())?;
        }
        Command::Import { file } => {
            let mut json = String::new();
            if file.as_os_str() == "-" {
                std::io::stdin().read_to_string(&mut json)?;
            } else {
                json = std::fs::read_to_string(&file)
                    .map_err(|error| format!("{}: {error}", file.display()))?;
            }
            let document = exchange::from_json(&json)?;
            exchange::import(&db, &document).await?;
            eprintln!("uhma: imported the event {:?}", document.event.slug);
        }
    }
    db.close().await?;
    Ok(())
}

/// Resolves on Ctrl+C or SIGTERM, so in-flight requests finish before the process exits.
async fn shutdown_signal() {
    let ctrl_c = async {
        tokio::signal::ctrl_c().await.expect("listen for Ctrl+C");
    };
    #[cfg(unix)]
    let terminate = async {
        tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
            .expect("listen for SIGTERM")
            .recv()
            .await;
    };
    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        () = ctrl_c => {}
        () = terminate => {}
    }
}
