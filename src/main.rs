//! `docs-rag`: one binary, one subcommand per interface. Logs go to stderr; stdout carries
//! answers (CLI) or the MCP protocol (`mcp`).

use std::process::ExitCode;

use clap::{Parser, Subcommand};
use docs_rag_rs::config::Config;
use docs_rag_rs::{api, db, health, logging};

#[derive(Parser)]
#[command(
    name = "docs-rag",
    version,
    about = "Answers questions about the awesome-localstack documentation, with citations"
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Build the index from the corpus manifest.
    Ingest,
    /// Ranked chunks with citations, no model.
    Search { query: String },
    /// Answer a question with citations.
    Ask { question: String },
    /// MCP server over stdio.
    Mcp,
    /// HTTP API on the local port.
    Serve,
    /// Run the golden dataset and print a report.
    Eval,
    /// Container healthcheck: probes `GET /health` on the local port.
    #[command(alias = "health")]
    Healthcheck,
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    let config = match Config::from_env() {
        Ok(config) => config,
        Err(error) => {
            eprintln!("docs-rag: {error}");
            return ExitCode::FAILURE;
        }
    };
    if matches!(cli.command, Command::Healthcheck) {
        return if health::probe(config.port) {
            ExitCode::SUCCESS
        } else {
            ExitCode::FAILURE
        };
    }
    logging::init();
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("Tokio runtime");
    runtime.block_on(run(cli.command, config))
}

async fn run(command: Command, config: Config) -> ExitCode {
    match command {
        Command::Serve => serve(config).await,
        Command::Healthcheck => unreachable!("handled before the runtime starts"),
        Command::Ingest
        | Command::Search { .. }
        | Command::Ask { .. }
        | Command::Mcp
        | Command::Eval => {
            eprintln!("docs-rag: not implemented yet");
            ExitCode::from(2)
        }
    }
}

async fn serve(config: Config) -> ExitCode {
    tracing::info!("Starting docs-rag {}", env!("CARGO_PKG_VERSION"));
    let pool = match db::connect_and_migrate(&config.database_url).await {
        Ok(pool) => pool,
        Err(error) => {
            tracing::error!("Cannot prepare the database: {error}");
            return ExitCode::FAILURE;
        }
    };
    let listener = match tokio::net::TcpListener::bind(("0.0.0.0", config.port)).await {
        Ok(listener) => listener,
        Err(error) => {
            tracing::error!("Cannot listen on port {}: {error}", config.port);
            return ExitCode::FAILURE;
        }
    };
    tracing::info!("docs-rag listening on port {}", config.port);
    let served = axum::serve(listener, api::router(api::AppState { pool: pool.clone() }))
        .with_graceful_shutdown(shutdown_signal())
        .await;
    pool.close().await;
    match served {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            tracing::error!("Server failed: {error}");
            ExitCode::FAILURE
        }
    }
}

async fn shutdown_signal() {
    let interrupt = tokio::signal::ctrl_c();
    #[cfg(unix)]
    {
        let mut terminate =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
                .expect("SIGTERM handler");
        tokio::select! {
            _ = interrupt => {}
            _ = terminate.recv() => {}
        }
    }
    #[cfg(not(unix))]
    let _ = interrupt.await;
    tracing::info!("Shutting down");
}
