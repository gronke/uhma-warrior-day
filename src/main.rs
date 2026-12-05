//! The `uhma` command: serves the web application, invites members, and exports and imports
//! events as JSON.

use std::io::{Read, Write};
use std::net::SocketAddr;
use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Parser, Subcommand};
use tokio::net::TcpListener;
use uhma::access::Access;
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
    /// Invite USERNAME and print the temporary password they log in with once.
    Invite {
        username: String,
        /// The member's name as others see it.
        #[arg(long)]
        name: String,
        /// Make the member an organizer, who may invite others.
        #[arg(long)]
        organizer: bool,
    },
}

#[tokio::main]
async fn main() -> ExitCode {
    // zutritt's audit trail (`auth::…`) and access lines; RUST_LOG overrides the filter.
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "auth=info,access=info".into()),
        )
        .with_writer(std::io::stderr)
        .init();
    let cli = Cli::parse();
    match run(cli).await {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("uhma: {error}");
            ExitCode::FAILURE
        }
    }
}

async fn run(cli: Cli) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let db = uhma::db::open(&cli.database).await?;
    match cli.command.unwrap_or(Command::Serve) {
        Command::Serve => {
            let access = Access::open(db.clone(), true).await?;
            let app = access.router(&csrf_secret()?)?;
            let listener = TcpListener::bind(cli.listen).await?;
            eprintln!("UHMA listening on http://{}", listener.local_addr()?);
            // The peer address keys the per-IP limits where no proxy names the client.
            axum::serve(
                listener,
                app.into_make_service_with_connect_info::<SocketAddr>(),
            )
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
        Command::Invite {
            username,
            name,
            organizer,
        } => {
            let access = Access::open(db.clone(), false).await?;
            let temporary = access.invite(&username, &name, organizer).await?;
            println!("{temporary}");
            eprintln!(
                "uhma: invited {username:?}; they log in with this temporary password once and choose their own"
            );
        }
    }
    db.close().await?;
    Ok(())
}

/// The secret the CSRF tokens are keyed with: `UHMA_CSRF_SECRET`, or random bytes, with which
/// every restart invalidates the tokens of open pages.
fn csrf_secret() -> std::io::Result<Vec<u8>> {
    if let Some(secret) = std::env::var_os("UHMA_CSRF_SECRET").filter(|secret| !secret.is_empty()) {
        return Ok(secret.into_encoded_bytes());
    }
    eprintln!(
        "uhma: UHMA_CSRF_SECRET is not set; a random secret ends open pages' tokens at restart"
    );
    let mut secret = vec![0; 32];
    std::fs::File::open("/dev/urandom")?.read_exact(&mut secret)?;
    Ok(secret)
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
