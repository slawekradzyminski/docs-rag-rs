//! `docs-rag`: one binary, one subcommand per interface. Logs go to stderr; stdout carries
//! answers (CLI) or the MCP protocol (`mcp`).

use std::collections::HashMap;
use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Parser, Subcommand};
use docs_rag_rs::config::{Config, Mode, Strategy};
use docs_rag_rs::corpus::{self, Manifest, Origin};
use docs_rag_rs::llm::anthropic::AnthropicClient;
use docs_rag_rs::{agent, api, db, eval, health, index, logging};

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
    Ask {
        question: String,
        /// `llm` (needs `ANTHROPIC_API_KEY`) or `mock` (no model); default `RAG_MODE`.
        #[arg(long)]
        mode: Option<String>,
        /// `agentic` or `single-shot`; default `RAG_STRATEGY`.
        #[arg(long)]
        strategy: Option<String>,
        /// Print the whole response as JSON (retrieved chunks, tool calls, usage, trace id).
        #[arg(long)]
        json: bool,
    },
    /// MCP server over stdio.
    Mcp,
    /// HTTP API on the local port.
    Serve,
    /// Run the golden dataset and print a report.
    Eval(EvalArgs),
    /// Container healthcheck: probes `GET /health` on the local port.
    #[command(alias = "health")]
    Healthcheck,
    /// Write the chunked corpus to a file (no database): the index shipped in the image.
    Snapshot {
        /// The file to write.
        #[arg(long)]
        out: PathBuf,
        #[command(flatten)]
        corpus: CorpusArgs,
    },
    /// Copy the allowlisted documents of every repository from the corpus cache to a folder:
    /// the workspace the `harness` strategy answers from (`RAG_HARNESS_WORKSPACE`).
    Workspace {
        /// The folder to fill (created; must be empty or absent).
        #[arg(long)]
        out: PathBuf,
        /// The corpus manifest.
        #[arg(long, env = "RAG_CORPUS", default_value = "corpus.toml")]
        manifest: PathBuf,
        /// Where `docs-rag ingest` fetched the repositories.
        #[arg(long, env = "RAG_CORPUS_CACHE", default_value = ".corpus")]
        cache: PathBuf,
    },
}

#[derive(clap::Args)]
struct IngestArgs {
    #[command(flatten)]
    corpus: CorpusArgs,
    /// Load this snapshot file instead of reading the repositories.
    #[arg(long, conflicts_with_all = ["checkouts", "local"])]
    snapshot: Option<PathBuf>,
}

#[derive(clap::Args)]
struct CorpusArgs {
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
    /// Fail (exit 1) when recall@10 over the in-scope tuning questions is below this (a
    /// regression gate: the held-out questions are reported, never gated or tuned on).
    #[arg(long)]
    min_recall10: Option<f64>,
    /// Print JSON instead of a Markdown report.
    #[arg(long)]
    json: bool,
    /// Answer evaluation: strategies to run (repeatable; default agentic and single-shot).
    /// `full-context` is the costly baseline: about $2 for its first question. `harness` runs
    /// Claude Code (`claude -p`) over `RAG_HARNESS_WORKSPACE`.
    #[arg(
        long = "strategy",
        value_name = "agentic|single-shot|harness|full-context"
    )]
    strategies: Vec<String>,
    /// Answer evaluation: only these question ids (comma-separated).
    #[arg(long, value_delimiter = ',')]
    only: Vec<String>,
    /// Answer evaluation: the judge model.
    #[arg(long, env = "RAG_JUDGE_MODEL", default_value = eval::judge::DEFAULT_JUDGE_MODEL)]
    judge_model: String,
    /// Answer evaluation: questions in flight at once.
    #[arg(long, default_value_t = 3)]
    concurrency: usize,
    /// Answer evaluation: write `<PREFIX>.md` and `<PREFIX>.json`.
    #[arg(long, value_name = "PREFIX")]
    out: Option<PathBuf>,
    /// Check the judge against hand-labelled answers instead (no answers generated).
    #[arg(long, value_name = "PATH")]
    judge_check: Option<PathBuf>,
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
    let _ = rustls::crypto::ring::default_provider().install_default();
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
        Command::Snapshot { out, corpus } => snapshot(&out, corpus).await,
        Command::Workspace {
            out,
            manifest,
            cache,
        } => workspace(&out, &manifest, &cache),
        Command::Search {
            query,
            repo,
            limit,
            json,
        } => search(&config, &query, repo.as_deref(), limit, json).await,
        Command::Eval(args) => eval(&config, args).await,
        Command::Ask {
            question,
            mode,
            strategy,
            json,
        } => {
            ask(
                config,
                &question,
                mode.as_deref(),
                strategy.as_deref(),
                json,
            )
            .await
        }
        Command::Mcp => mcp(config).await,
    }
}

/// The migrated pool, with `RAG_SNAPSHOT` loaded when the database does not hold it yet.
async fn connect(config: &Config) -> Option<sqlx::PgPool> {
    let pool = connect_bare(config).await?;
    if let Some(path) = &config.snapshot {
        match docs_rag_rs::snapshot::ensure(&pool, path).await {
            Ok(Some(stats)) => tracing::info!(
                "Loaded the index snapshot {}: {} sources, {} documents, {} chunks",
                path.display(),
                stats.sources,
                stats.documents,
                stats.chunks
            ),
            Ok(None) => tracing::debug!("The index already holds {}", path.display()),
            Err(error) => {
                eprintln!("docs-rag: {error}");
                return None;
            }
        }
    }
    Some(pool)
}

async fn connect_bare(config: &Config) -> Option<sqlx::PgPool> {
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

/// Fetches and chunks the corpus as `args` says.
async fn collect(args: CorpusArgs) -> Result<Vec<corpus::Source>, String> {
    let manifest = Manifest::load(&args.manifest).map_err(|e| e.to_string())?;
    let mut overrides = HashMap::new();
    for entry in &args.local {
        let Some((name, path)) = entry.split_once('=') else {
            return Err(format!("--local takes NAME=PATH, got {entry:?}"));
        };
        if !manifest.repos.iter().any(|r| r.name == name) {
            return Err(format!(
                "--local {name}: no such repository in the manifest"
            ));
        }
        overrides.insert(name.to_owned(), PathBuf::from(path));
    }
    let origin = match args.checkouts {
        Some(dir) => Origin::Local(dir),
        None => Origin::Fetch(args.cache),
    };
    let sources =
        tokio::task::spawn_blocking(move || corpus::collect(&manifest, &origin, &overrides))
            .await
            .map_err(|e| format!("reading the corpus failed: {e}"))?
            .map_err(|e| e.to_string())?;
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
    Ok(sources)
}

async fn snapshot(out: &std::path::Path, args: CorpusArgs) -> ExitCode {
    let sources = match collect(args).await {
        Ok(sources) => sources,
        Err(error) => {
            eprintln!("docs-rag: {error}");
            return ExitCode::FAILURE;
        }
    };
    let chunks: usize = sources
        .iter()
        .flat_map(|s| &s.documents)
        .map(|d| d.parsed.chunks.len())
        .sum();
    let repos = sources.len();
    match docs_rag_rs::snapshot::write(out, sources) {
        Ok(fingerprint) => {
            println!(
                "Wrote {} ({repos} sources, {chunks} chunks, sha256 {fingerprint})",
                out.display()
            );
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("docs-rag: {error}");
            ExitCode::FAILURE
        }
    }
}

async fn ingest(config: &Config, args: IngestArgs) -> ExitCode {
    let sources = match &args.snapshot {
        Some(path) => docs_rag_rs::snapshot::read(path).map(|(sources, _)| sources),
        None => collect(args.corpus).await,
    };
    let sources = match sources {
        Ok(sources) => sources,
        Err(error) => {
            eprintln!("docs-rag: {error}");
            return ExitCode::FAILURE;
        }
    };
    let Some(pool) = connect_bare(config).await else {
        return ExitCode::FAILURE;
    };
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

fn workspace(
    out: &std::path::Path,
    manifest: &std::path::Path,
    cache: &std::path::Path,
) -> ExitCode {
    let manifest = match Manifest::load(manifest) {
        Ok(manifest) => manifest,
        Err(error) => {
            eprintln!("docs-rag: {error}");
            return ExitCode::FAILURE;
        }
    };
    if std::fs::read_dir(out).is_ok_and(|mut d| d.next().is_some()) {
        eprintln!("docs-rag: {} is not empty", out.display());
        return ExitCode::FAILURE;
    }
    match docs_rag_rs::harness::prepare_workspace(&manifest, cache, out) {
        Ok(files) => {
            eprintln!("Copied {files} documents to {}", out.display());
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("docs-rag: {error}");
            ExitCode::FAILURE
        }
    }
}

async fn eval(config: &Config, args: EvalArgs) -> ExitCode {
    if let Some(path) = &args.judge_check {
        return judge_check(config, path, &args).await;
    }
    let golden = match eval::Golden::load(&args.golden) {
        Ok(golden) => golden,
        Err(error) => {
            eprintln!("docs-rag: {error}");
            return ExitCode::FAILURE;
        }
    };
    if !args.retrieval_only {
        return answer_eval(config, &golden, &args).await;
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
    let gated = report
        .groups
        .get("split:tuning")
        .map_or(report.recall_at_10, |g| g.recall_at_10);
    match args.min_recall10 {
        Some(min) if gated < min => {
            eprintln!(
                "docs-rag: recall@10 over the tuning questions {gated:.3} is below the gate {min:.3}"
            );
            ExitCode::FAILURE
        }
        _ => ExitCode::SUCCESS,
    }
}

fn eval_client(config: &Config) -> Option<AnthropicClient> {
    match AnthropicClient::new(&config.llm) {
        Ok(client) => Some(client),
        Err(error) => {
            eprintln!("docs-rag: {error}");
            None
        }
    }
}

async fn answer_eval(config: &Config, golden: &eval::Golden, args: &EvalArgs) -> ExitCode {
    let mut strategies = Vec::new();
    for name in if args.strategies.is_empty() {
        vec!["agentic".to_owned(), "single-shot".to_owned()]
    } else {
        args.strategies.clone()
    } {
        let Ok(strategy) = name.parse::<Strategy>() else {
            eprintln!("docs-rag: --strategy must be agentic, single-shot, harness or full-context");
            return ExitCode::from(2);
        };
        strategies.push(strategy);
    }
    let questions: Vec<eval::Question> = golden
        .questions
        .iter()
        .filter(|q| args.only.is_empty() || args.only.contains(&q.id))
        .cloned()
        .collect();
    if questions.is_empty() {
        eprintln!("docs-rag: no question matches --only");
        return ExitCode::from(2);
    }
    let Some(client) = eval_client(config) else {
        return ExitCode::FAILURE;
    };
    let Some(pool) = connect(config).await else {
        return ExitCode::FAILURE;
    };
    let mut llm = config.llm.clone();
    llm.mode = Mode::Llm;
    let options = eval::answers::Options {
        strategies,
        judge_model: args.judge_model.clone(),
        concurrency: args.concurrency,
    };
    let library = agent::PgLibrary(pool);
    let results =
        match eval::answers::run(&client, &client, &library, &llm, &questions, &options).await {
            Ok(results) => results,
            Err(error) => {
                eprintln!("docs-rag: evaluation failed: {error}");
                return ExitCode::FAILURE;
            }
        };
    let report = eval::answers::AnswerReport::new(
        &llm,
        &args.judge_model,
        &args.golden.display().to_string(),
        results,
    );
    let json = serde_json::to_string_pretty(&report).expect("JSON");
    let markdown = report.markdown();
    if let Some(prefix) = &args.out {
        for (extension, text) in [("md", &markdown), ("json", &json)] {
            let path = prefix.with_extension(extension);
            if let Err(error) = std::fs::write(&path, text) {
                eprintln!("docs-rag: cannot write {}: {error}", path.display());
                return ExitCode::FAILURE;
            }
            eprintln!("Wrote {}", path.display());
        }
    }
    if args.json {
        println!("{json}");
    } else {
        print!("{markdown}");
    }
    ExitCode::SUCCESS
}

async fn judge_check(config: &Config, path: &std::path::Path, args: &EvalArgs) -> ExitCode {
    let cases = match eval::check::Cases::load(path) {
        Ok(cases) => cases,
        Err(error) => {
            eprintln!("docs-rag: {error}");
            return ExitCode::FAILURE;
        }
    };
    let Some(client) = eval_client(config) else {
        return ExitCode::FAILURE;
    };
    let report = match eval::check::run(&client, &args.judge_model, &cases).await {
        Ok(report) => report,
        Err(error) => {
            eprintln!("docs-rag: judge check failed: {error}");
            return ExitCode::FAILURE;
        }
    };
    let markdown = report.markdown();
    if let Some(prefix) = &args.out {
        let path = prefix.with_extension("md");
        if let Err(error) = std::fs::write(&path, &markdown) {
            eprintln!("docs-rag: cannot write {}: {error}", path.display());
            return ExitCode::FAILURE;
        }
        eprintln!("Wrote {}", path.display());
    }
    if args.json {
        println!("{}", serde_json::to_string_pretty(&report).expect("JSON"));
    } else {
        print!("{markdown}");
    }
    ExitCode::SUCCESS
}

async fn ask(
    mut config: Config,
    question: &str,
    mode: Option<&str>,
    strategy: Option<&str>,
    json: bool,
) -> ExitCode {
    if let Some(mode) = mode {
        let Ok(mode) = mode.parse() else {
            eprintln!("docs-rag: --mode must be llm or mock, got {mode:?}");
            return ExitCode::FAILURE;
        };
        config.llm.mode = mode;
    }
    if let Some(strategy) = strategy {
        let Some(strategy) = Strategy::parse_runtime(strategy) else {
            eprintln!(
                "docs-rag: --strategy must be {}, got {strategy:?} (full-context runs only in `docs-rag eval`)",
                Strategy::RUNTIME
            );
            return ExitCode::FAILURE;
        };
        config.llm.strategy = strategy;
    }
    let provider = match config.llm.mode {
        Mode::Mock => None,
        Mode::Llm => match AnthropicClient::new(&config.llm) {
            Ok(client) => Some(client),
            Err(error) => {
                eprintln!("docs-rag: {error}");
                return ExitCode::FAILURE;
            }
        },
    };
    let Some(pool) = connect(&config).await else {
        return ExitCode::FAILURE;
    };
    let library = agent::PgLibrary(pool);
    let answer = match agent::ask(provider.as_ref(), &library, &config.llm, question).await {
        Ok(answer) => answer,
        Err(error) => {
            eprintln!("docs-rag: {error}");
            return ExitCode::FAILURE;
        }
    };
    if json {
        println!("{}", serde_json::to_string_pretty(&answer).expect("JSON"));
        return ExitCode::SUCCESS;
    }
    println!("{}", answer.answer);
    let verified: Vec<&str> = answer
        .citations
        .iter()
        .filter(|c| c.verified)
        .map(|c| c.citation.as_str())
        .collect();
    if !answer.refused && !verified.is_empty() {
        println!("\nSources:");
        for citation in verified {
            println!("  {citation}");
        }
    }
    eprintln!(
        "\n[{} · {} · {} tool rounds · {} in / {} out tokens ({} cached) · {} dropped citations · trace {}]",
        answer.model.as_deref().unwrap_or("mock"),
        answer.strategy.name(),
        answer.rounds,
        answer.usage.input_tokens,
        answer.usage.output_tokens,
        answer.usage.cache_read_input_tokens,
        answer.dropped_citations.len(),
        answer.trace_id
    );
    ExitCode::SUCCESS
}

async fn mcp(config: Config) -> ExitCode {
    let Some(pool) = connect(&config).await else {
        return ExitCode::FAILURE;
    };
    tracing::info!("docs-rag MCP server on stdio");
    let server = docs_rag_rs::mcp::DocsServer::new(agent::PgLibrary(pool), config.llm);
    match docs_rag_rs::mcp::serve_stdio(server).await {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("docs-rag: MCP server failed: {error}");
            ExitCode::FAILURE
        }
    }
}

async fn serve(config: Config) -> ExitCode {
    tracing::info!("Starting docs-rag {}", env!("CARGO_PKG_VERSION"));
    // ADR 10: without a key the service refuses to start in llm mode.
    if config.llm.mode == Mode::Llm && config.llm.api_key.is_none() {
        eprintln!("docs-rag: {}", docs_rag_rs::llm::LlmError::MissingKey);
        return ExitCode::FAILURE;
    }
    let Some(pool) = connect(&config).await else {
        return ExitCode::FAILURE;
    };
    let listener = match tokio::net::TcpListener::bind(("0.0.0.0", config.port)).await {
        Ok(listener) => listener,
        Err(error) => {
            tracing::error!("Cannot listen on port {}: {error}", config.port);
            return ExitCode::FAILURE;
        }
    };
    tracing::info!("docs-rag listening on port {}", config.port);
    let served = axum::serve(
        listener,
        api::router(api::AppState::new(pool.clone(), config.llm.clone())),
    )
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
