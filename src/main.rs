//! `docs-rag`: one binary, one subcommand per interface. Logs go to stderr; stdout carries
//! answers (CLI) or the MCP protocol (`mcp`).

use std::collections::HashMap;
use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Parser, Subcommand};
use docs_rag_rs::config::Config;
use docs_rag_rs::corpus::{self, Manifest, Origin};
use docs_rag_rs::{api, db, eval, health, index, logging};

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
    Ingest(IngestArgs),
    /// Ranked chunks with citations, no model.
    Search {
        query: String,
        /// Only this repository.
        #[arg(long)]
        repo: Option<String>,
        /// How many chunks.
        #[arg(long, short = 'k', default_value_t = 5)]
        limit: usize,
        /// Print JSON instead of text.
        #[arg(long)]
        json: bool,
    },
    /// Answer a question with citations.
    Ask { question: String },
    /// MCP server over stdio.
    Mcp,
    /// HTTP API on the local port.
    Serve,
    /// Run the golden dataset and print a report.
    Eval(EvalArgs),
    /// Container healthcheck: probes `GET /health` on the local port.
    #[command(alias = "health")]
    Healthcheck,
}

#[derive(clap::Args)]
struct IngestArgs {
    /// The corpus manifest.
    #[arg(long, env = "RAG_CORPUS", default_value = "corpus.toml")]
    manifest: PathBuf,
    /// Where repositories are fetched to.
    #[arg(long, env = "RAG_CORPUS_CACHE", default_value = ".corpus")]
    cache: PathBuf,
    /// Read existing checkouts, `<dir>/<repo name>`, at whatever they have checked out,
    /// instead of fetching each repository at its ref.
    #[arg(long, conflicts_with = "cache")]
    checkouts: Option<PathBuf>,
    /// One repository from a local checkout: `name=path`. Repeatable.
    #[arg(long = "local", value_name = "NAME=PATH")]
    local: Vec<String>,
}

#[derive(clap::Args)]
struct EvalArgs {
    /// The golden dataset.
    #[arg(long, default_value = "eval/golden.yaml")]
    golden: PathBuf,
    /// Retrieval metrics only (no model, no key).
    #[arg(long)]
    retrieval_only: bool,
    /// Fail (exit 1) when recall@10 over the in-scope questions is below this.
    #[arg(long)]
    min_recall10: Option<f64>,
    /// Print JSON instead of a Markdown report.
    #[arg(long)]
    json: bool,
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
        Command::Ingest(args) => ingest(&config, args).await,
        Command::Search {
            query,
            repo,
            limit,
            json,
        } => search(&config, &query, repo.as_deref(), limit, json).await,
        Command::Eval(args) => eval(&config, args).await,
        Command::Ask { .. } | Command::Mcp => {
            eprintln!("docs-rag: not implemented yet");
            ExitCode::from(2)
        }
    }
}

async fn connect(config: &Config) -> Option<sqlx::PgPool> {
    match db::connect_and_migrate(&config.database_url).await {
        Ok(pool) => Some(pool),
        Err(error) => {
            eprintln!(
                "docs-rag: cannot prepare the database at {}: {error}",
                docs_rag_rs::config::redact_url(&config.database_url)
            );
            None
        }
    }
}

async fn ingest(config: &Config, args: IngestArgs) -> ExitCode {
    let manifest = match Manifest::load(&args.manifest) {
        Ok(manifest) => manifest,
        Err(error) => {
            eprintln!("docs-rag: {error}");
            return ExitCode::FAILURE;
        }
    };
    let mut overrides = HashMap::new();
    for entry in &args.local {
        let Some((name, path)) = entry.split_once('=') else {
            eprintln!("docs-rag: --local takes NAME=PATH, got {entry:?}");
            return ExitCode::FAILURE;
        };
        if !manifest.repos.iter().any(|r| r.name == name) {
            eprintln!("docs-rag: --local {name}: no such repository in the manifest");
            return ExitCode::FAILURE;
        }
        overrides.insert(name.to_owned(), PathBuf::from(path));
    }
    let origin = match args.checkouts {
        Some(dir) => Origin::Local(dir),
        None => Origin::Fetch(args.cache),
    };
    let Some(pool) = connect(config).await else {
        return ExitCode::FAILURE;
    };
    let collected =
        tokio::task::spawn_blocking(move || corpus::collect(&manifest, &origin, &overrides)).await;
    let sources = match collected {
        Ok(Ok(sources)) => sources,
        Ok(Err(error)) => {
            eprintln!("docs-rag: {error}");
            return ExitCode::FAILURE;
        }
        Err(error) => {
            eprintln!("docs-rag: reading the corpus failed: {error}");
            return ExitCode::FAILURE;
        }
    };
    for source in &sources {
        for refused in &source.refused {
            tracing::warn!(
                "Refused a chunk of {}/{} ({}): it looks like a {}",
                source.spec.name,
                refused.path,
                refused.heading,
                refused.kind
            );
        }
        for (path, reason) in &source.skipped {
            tracing::warn!("Skipped {}/{path}: {reason}", source.spec.name);
        }
    }
    match index::replace(&pool, &sources).await {
        Ok(stats) => {
            for source in &sources {
                let chunks: usize = source.documents.iter().map(|d| d.parsed.chunks.len()).sum();
                println!(
                    "{:<30} {:<10} {:>4} documents {:>5} chunks",
                    source.spec.name,
                    source.version,
                    source.documents.len(),
                    chunks
                );
            }
            println!(
                "Indexed {} sources, {} documents, {} chunks",
                stats.sources, stats.documents, stats.chunks
            );
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("docs-rag: writing the index failed: {error}");
            ExitCode::FAILURE
        }
    }
}

async fn search(
    config: &Config,
    query: &str,
    repo: Option<&str>,
    limit: usize,
    json: bool,
) -> ExitCode {
    let Some(pool) = connect(config).await else {
        return ExitCode::FAILURE;
    };
    let hits = match index::search(&pool, query, repo, limit).await {
        Ok(hits) => hits,
        Err(error) => {
            eprintln!("docs-rag: search failed: {error}");
            return ExitCode::FAILURE;
        }
    };
    if json {
        println!("{}", serde_json::to_string_pretty(&hits).expect("JSON"));
        return ExitCode::SUCCESS;
    }
    if hits.is_empty() {
        println!("No matching documentation.");
    }
    for (i, hit) in hits.iter().enumerate() {
        println!("{}. [{}] score {:.4}", i + 1, hit.citation, hit.score);
        let preview: String = hit.content.chars().take(300).collect();
        for line in preview.lines().take(6) {
            println!("   {line}");
        }
        println!();
    }
    ExitCode::SUCCESS
}

async fn eval(config: &Config, args: EvalArgs) -> ExitCode {
    let golden = match eval::Golden::load(&args.golden) {
        Ok(golden) => golden,
        Err(error) => {
            eprintln!("docs-rag: {error}");
            return ExitCode::FAILURE;
        }
    };
    if !args.retrieval_only {
        eprintln!("docs-rag: only --retrieval-only is implemented so far");
        return ExitCode::from(2);
    }
    let Some(pool) = connect(config).await else {
        return ExitCode::FAILURE;
    };
    let report = match eval::retrieval(&pool, &golden).await {
        Ok(report) => report,
        Err(error) => {
            eprintln!("docs-rag: evaluation failed: {error}");
            return ExitCode::FAILURE;
        }
    };
    if args.json {
        println!("{}", serde_json::to_string_pretty(&report).expect("JSON"));
    } else {
        print!("{}", report.markdown());
    }
    match args.min_recall10 {
        Some(min) if report.recall_at_10 < min => {
            eprintln!(
                "docs-rag: recall@10 {:.3} is below the gate {min:.3}",
                report.recall_at_10
            );
            ExitCode::FAILURE
        }
        _ => ExitCode::SUCCESS,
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
