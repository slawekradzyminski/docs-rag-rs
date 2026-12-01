//! `docs-rag`: one binary, one subcommand per job. Logs go to stderr; stdout carries answers (CLI)
//! or the MCP protocol (`mcp`).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::{Parser, Subcommand};
use docs_rag_rs::config::{Config, Mode};
use docs_rag_rs::corpus::{self, Manifest, Origin};
use docs_rag_rs::kb::Kb;
use docs_rag_rs::llm::anthropic::AnthropicClient;
use docs_rag_rs::{answer, eval, harness, kb, logging, mcp, search};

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
    /// Build the knowledge base: the allowlisted documents of corpus.toml, an INDEX.md and a
    /// sources.json.
    Build(BuildArgs),
    /// Search the knowledge base without a model.
    Search {
        query: String,
        /// Only this repository.
        #[arg(long)]
        repo: Option<String>,
        /// How many documents.
        #[arg(short = 'k', long, default_value_t = 8)]
        limit: usize,
        #[arg(long)]
        json: bool,
    },
    /// List the repositories and their versions, or one repository's documents.
    Sources {
        #[arg(long)]
        repo: Option<String>,
    },
    /// Print one document, or one section of it.
    Read {
        /// `repo/path`, e.g. `awesome-localstack/docs/EVENT_FEED.md`.
        document: String,
        #[arg(long)]
        anchor: Option<String>,
    },
    /// Answer a question with citations.
    Ask {
        question: String,
        /// `llm` (Claude Code, needs `ANTHROPIC_API_KEY`) or `mock` (no model); default
        /// `RAG_MODE`.
        #[arg(long)]
        mode: Option<String>,
        /// Print the whole answer as JSON (documents consulted, tool calls, usage, cost).
        #[arg(long)]
        json: bool,
    },
    /// MCP server over stdio.
    Mcp,
    /// Run the golden dataset and print a report.
    Eval(EvalArgs),
}

#[derive(clap::Args)]
struct BuildArgs {
    /// The folder to write (absent or empty).
    #[arg(long, default_value = "kb")]
    out: PathBuf,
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
    /// Keyless: how well `search_docs` ranks the expected documents (recall@5, recall@10, MRR).
    #[arg(long)]
    search_only: bool,
    /// With --search-only: fail (exit 1) when recall@10 over the in-scope tuning questions is
    /// below this.
    #[arg(long)]
    min_recall10: Option<f64>,
    /// Print JSON instead of a Markdown report.
    #[arg(long)]
    json: bool,
    /// Only these question ids (comma-separated).
    #[arg(long, value_delimiter = ',')]
    only: Vec<String>,
    /// The judge model.
    #[arg(long, env = "RAG_JUDGE_MODEL", default_value = eval::judge::DEFAULT_JUDGE_MODEL)]
    judge_model: String,
    /// Questions in flight at once.
    #[arg(long, default_value_t = 3)]
    concurrency: usize,
    /// Write `<PREFIX>.md` and `<PREFIX>.json`.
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
    logging::init();
    let runtime = match tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(error) => {
            eprintln!("docs-rag: cannot start the async runtime: {error}");
            return ExitCode::FAILURE;
        }
    };
    runtime.block_on(async move {
        match cli.command {
            Command::Build(args) => build(args).await,
            Command::Search {
                query,
                repo,
                limit,
                json,
            } => with_kb(&config, |kb| {
                search(kb, &query, repo.as_deref(), limit, json)
            }),
            Command::Sources { repo } => with_kb(&config, |kb| sources(kb, repo.as_deref())),
            Command::Read { document, anchor } => {
                with_kb(&config, |kb| read(kb, &document, anchor.as_deref()))
            }
            Command::Ask {
                question,
                mode,
                json,
            } => ask(config, &question, mode.as_deref(), json).await,
            Command::Mcp => serve_mcp(config).await,
            Command::Eval(args) => eval(&config, args).await,
        }
    })
}

fn open(config: &Config) -> Option<Kb> {
    match Kb::open(&config.kb) {
        Ok(kb) => Some(kb),
        Err(error) => {
            eprintln!("docs-rag: {error}");
            None
        }
    }
}

fn with_kb(config: &Config, run: impl FnOnce(&Kb) -> ExitCode) -> ExitCode {
    open(config).map_or(ExitCode::FAILURE, |kb| run(&kb))
}

async fn build(args: BuildArgs) -> ExitCode {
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
    let out = args.out;
    let built = tokio::task::spawn_blocking(move || {
        let checkouts = corpus::checkout(&manifest, &origin, &overrides)?;
        kb::build(&checkouts, &out).map(|report| (report, out))
    })
    .await;
    match built {
        Ok(Ok((report, out))) => {
            for (document, why) in &report.skipped {
                tracing::info!("Skipped {document}: {why}");
            }
            println!(
                "Built {} with {} repositories, {} documents ({} KB){}",
                out.display(),
                report.sources,
                report.documents,
                report.bytes / 1024,
                if report.refused.is_empty() {
                    String::new()
                } else {
                    format!(
                        "; left out {} that looked like they held credentials",
                        report.refused.len()
                    )
                }
            );
            ExitCode::SUCCESS
        }
        Ok(Err(error)) => {
            eprintln!("docs-rag: {error}");
            ExitCode::FAILURE
        }
        Err(error) => {
            eprintln!("docs-rag: building failed: {error}");
            ExitCode::FAILURE
        }
    }
}

fn search(kb: &Kb, query: &str, repo: Option<&str>, limit: usize, json: bool) -> ExitCode {
    if let Some(repo) = repo
        && kb.source(repo).is_none()
    {
        eprintln!("docs-rag: no repository named {repo:?} is in the knowledge base");
        return ExitCode::FAILURE;
    }
    let hits = search::search(kb, query, repo, limit);
    if json {
        println!("{}", serde_json::to_string_pretty(&hits).expect("JSON"));
    } else {
        print!("{}", search::render(&hits));
    }
    ExitCode::SUCCESS
}

fn sources(kb: &Kb, repo: Option<&str>) -> ExitCode {
    match mcp::list(kb, repo) {
        Ok(text) => {
            print!("{text}");
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("docs-rag: {error}");
            ExitCode::FAILURE
        }
    }
}

fn read(kb: &Kb, document: &str, anchor: Option<&str>) -> ExitCode {
    match kb.read(document, anchor) {
        Ok(text) => {
            println!("{text}");
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("docs-rag: {error}");
            ExitCode::FAILURE
        }
    }
}

async fn ask(mut config: Config, question: &str, mode: Option<&str>, json: bool) -> ExitCode {
    if let Some(mode) = mode {
        let Ok(mode) = mode.parse() else {
            eprintln!("docs-rag: --mode must be llm or mock, got {mode:?}");
            return ExitCode::FAILURE;
        };
        config.llm.mode = mode;
    }
    let Some(kb) = open(&config) else {
        return ExitCode::FAILURE;
    };
    let answered = match config.llm.mode {
        Mode::Mock => Ok(answer::mock(&kb, question, 5)),
        Mode::Llm => harness::answer(&kb, &config.llm, question).await,
    };
    let answer = match answered {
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
    eprintln!(
        "\n[{} · {} turns · {} tool calls · {} documents consulted · {} · {} dropped citations · trace {}]",
        answer.model.as_deref().unwrap_or("mock"),
        answer.turns,
        answer.tool_calls.len(),
        answer.consulted.len(),
        answer
            .cost_usd
            .map_or_else(|| "no cost".to_owned(), |c| format!("${c:.3}")),
        answer.dropped_citations.len(),
        answer.trace_id
    );
    ExitCode::SUCCESS
}

async fn serve_mcp(config: Config) -> ExitCode {
    let Some(kb) = open(&config) else {
        return ExitCode::FAILURE;
    };
    tracing::info!(
        "MCP server on stdio over {} ({} repositories)",
        config.kb.display(),
        kb.sources().len()
    );
    match mcp::serve_stdio(mcp::DocsServer::new(kb, config.llm)).await {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("docs-rag: MCP server failed: {error}");
            ExitCode::FAILURE
        }
    }
}

fn write(prefix: &Path, extension: &str, text: &str) -> bool {
    let path = prefix.with_extension(extension);
    match std::fs::write(&path, text) {
        Ok(()) => {
            eprintln!("Wrote {}", path.display());
            true
        }
        Err(error) => {
            eprintln!("docs-rag: cannot write {}: {error}", path.display());
            false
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
    let Some(kb) = open(config) else {
        return ExitCode::FAILURE;
    };
    if args.search_only {
        let report = eval::retrieval(&kb, &golden);
        if args.json {
            println!("{}", serde_json::to_string_pretty(&report).expect("JSON"));
        } else {
            print!("{}", report.markdown());
        }
        let gated = report
            .groups
            .get("split:tuning")
            .map_or(report.recall_at_10, |g| g.recall_at_10);
        return match args.min_recall10 {
            Some(min) if gated < min => {
                eprintln!(
                    "docs-rag: recall@10 over the tuning questions {gated:.3} is below the gate {min:.3}"
                );
                ExitCode::FAILURE
            }
            _ => ExitCode::SUCCESS,
        };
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
    let judge = match AnthropicClient::new(&config.llm) {
        Ok(client) => client,
        Err(error) => {
            eprintln!("docs-rag: the judge needs the Messages API: {error}");
            return ExitCode::FAILURE;
        }
    };
    let mut llm = config.llm.clone();
    llm.mode = Mode::Llm;
    let options = eval::answers::Options {
        judge_model: args.judge_model.clone(),
        concurrency: args.concurrency,
    };
    let results = match eval::answers::run(&kb, &llm, &judge, &questions, &options).await {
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
    if let Some(prefix) = &args.out
        && !(write(prefix, "md", &markdown) && write(prefix, "json", &json))
    {
        return ExitCode::FAILURE;
    }
    if args.json {
        println!("{json}");
    } else {
        print!("{markdown}");
    }
    ExitCode::SUCCESS
}

async fn judge_check(config: &Config, path: &Path, args: &EvalArgs) -> ExitCode {
    let cases = match eval::check::Cases::load(path) {
        Ok(cases) => cases,
        Err(error) => {
            eprintln!("docs-rag: {error}");
            return ExitCode::FAILURE;
        }
    };
    let client = match AnthropicClient::new(&config.llm) {
        Ok(client) => client,
        Err(error) => {
            eprintln!("docs-rag: {error}");
            return ExitCode::FAILURE;
        }
    };
    let report = match eval::check::run(&client, &args.judge_model, &cases).await {
        Ok(report) => report,
        Err(error) => {
            eprintln!("docs-rag: judge check failed: {error}");
            return ExitCode::FAILURE;
        }
    };
    let markdown = report.markdown();
    if let Some(prefix) = &args.out
        && !write(prefix, "md", &markdown)
    {
        return ExitCode::FAILURE;
    }
    if args.json {
        println!("{}", serde_json::to_string_pretty(&report).expect("JSON"));
    } else {
        print!("{markdown}");
    }
    ExitCode::SUCCESS
}
