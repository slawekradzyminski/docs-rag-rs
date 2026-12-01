//! The MCP server (stdio).
//!
//! - `ask`: a complete, cited answer from the harness (Claude Code over the knowledge base). It
//!   needs `ANTHROPIC_API_KEY` (or another harness credential) in `llm` mode; in `mock` mode it
//!   quotes the best matching lines.
//! - `search_docs`, `read_document`, `list_sources`: keyless access to the same knowledge base,
//!   so the student's own agent (Claude Code, Cursor) can do the reasoning itself.

use std::fmt::Write as _;
use std::sync::Arc;

use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::{CallToolResult, ContentBlock};
use rmcp::schemars::JsonSchema;
use rmcp::{ServerHandler, tool, tool_handler, tool_router};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::answer;
use crate::config::{LlmConfig, Mode};
use crate::harness;
use crate::kb::{self, Kb};
use crate::search;

/// Hits `search_docs` returns unless asked for another number.
pub const DEFAULT_LIMIT: u32 = 8;
pub const MAX_LIMIT: u32 = 20;

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct SearchArgs {
    /// Words or identifiers to look for, in English (config keys, event names and paths work
    /// well).
    pub query: String,
    /// Only this repository, as `list_sources` names it.
    #[serde(default)]
    pub repo: Option<String>,
    /// How many documents, 1 to 20 (default 8).
    #[serde(default)]
    pub limit: Option<u32>,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct ReadArgs {
    /// The repository, as `list_sources` names it.
    pub repo: String,
    /// Path inside the repository, e.g. `docs/EVENT_FEED.md`.
    pub path: String,
    /// Optional: the anchor of one section (from `list_sources` or a citation).
    #[serde(default)]
    pub anchor: Option<String>,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct ListArgs {
    /// With a repository, list its documents and their sections instead of the repositories.
    #[serde(default)]
    pub repo: Option<String>,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct AskArgs {
    /// The question about the stack, in any language.
    pub question: String,
}

#[derive(Clone)]
pub struct DocsServer {
    kb: Arc<Kb>,
    config: Arc<LlmConfig>,
}

fn ok(text: String) -> CallToolResult {
    CallToolResult::success(vec![ContentBlock::text(text)])
}

fn error(message: impl std::fmt::Display) -> CallToolResult {
    CallToolResult::error(vec![ContentBlock::text(format!("Error: {message}"))])
}

impl DocsServer {
    pub fn new(kb: Kb, config: LlmConfig) -> Self {
        Self {
            kb: Arc::new(kb),
            config: Arc::new(config),
        }
    }
}

/// The repositories, or one repository's documents with their sections.
pub fn list(kb: &Kb, repo: Option<&str>) -> Result<String, String> {
    let mut out = String::new();
    match repo {
        None => {
            for s in kb.sources() {
                let _ = writeln!(
                    out,
                    "- {} @ {} ({} documents; {} at `{}`)",
                    s.repo,
                    s.version,
                    s.documents.len(),
                    s.url,
                    s.git_ref
                );
            }
        }
        Some(repo) => {
            let source = kb
                .source(repo)
                .ok_or_else(|| format!("no repository named {repo:?} is in the knowledge base"))?;
            for d in &source.documents {
                let _ = write!(out, "- {}: {}", d.path, d.title);
                let anchors: Vec<&str> = d.sections.iter().map(|s| s.anchor.as_str()).collect();
                if !anchors.is_empty() {
                    let _ = write!(out, " (#{})", anchors.join(", #"));
                }
                out.push('\n');
            }
        }
    }
    Ok(out)
}

#[tool_router]
impl DocsServer {
    #[tool(
        description = "Searches the stack's documentation (Markdown, Compose files, OpenAPI specs) without a model. Returns the best documents, each with its best lines and the citation to use.",
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    async fn search_docs(&self, Parameters(input): Parameters<SearchArgs>) -> CallToolResult {
        let limit = input.limit.unwrap_or(DEFAULT_LIMIT);
        if !(1..=MAX_LIMIT).contains(&limit) {
            return error(format!("`limit` must be an integer from 1 to {MAX_LIMIT}"));
        }
        let repo = input.repo.as_deref().filter(|r| !r.is_empty());
        if let Some(repo) = repo
            && self.kb.source(repo).is_none()
        {
            return error(format!(
                "no repository named {repo:?} is in the knowledge base"
            ));
        }
        let hits = search::search(&self.kb, &input.query, repo, limit as usize);
        ok(search::render(&hits))
    }

    #[tool(
        description = "Reads one document of the stack's documentation, or one section of it by anchor. Cite it as [repo/path@version] or [repo/path#anchor@version].",
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    async fn read_document(&self, Parameters(input): Parameters<ReadArgs>) -> CallToolResult {
        let document = format!("{}/{}", input.repo, input.path);
        let anchor = input.anchor.as_deref().map(|a| a.trim_start_matches('#'));
        match self.kb.read(&document, anchor) {
            Ok(text) => {
                let version = self
                    .kb
                    .source(&input.repo)
                    .map_or("", |s| s.version.as_str());
                let cite = kb::citation(&input.repo, &input.path, anchor, version);
                ok(format!("cite as [{cite}]\n\n{text}"))
            }
            Err(e) => error(e),
        }
    }

    #[tool(
        description = "Lists the repositories in the knowledge base and their versions; with `repo`, that repository's documents and section anchors.",
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    async fn list_sources(&self, Parameters(input): Parameters<ListArgs>) -> CallToolResult {
        match list(&self.kb, input.repo.as_deref().filter(|r| !r.is_empty())) {
            Ok(text) => ok(text),
            Err(e) => error(e),
        }
    }

    #[tool(
        description = "Answers a question about the stack with citations: Claude Code reads the documentation and answers (needs ANTHROPIC_API_KEY; in mock mode it quotes the best matching lines). The result also carries the documents consulted, the tool calls, token usage, cost and a trace id.",
        annotations(read_only_hint = true, open_world_hint = true)
    )]
    async fn ask(&self, Parameters(input): Parameters<AskArgs>) -> CallToolResult {
        let answered = match self.config.mode {
            Mode::Mock => Ok(answer::mock(&self.kb, &input.question, 5)),
            Mode::Llm => harness::answer(&self.kb, &self.config, &input.question).await,
        };
        match answered {
            Ok(answer) => {
                let mut result =
                    CallToolResult::structured(serde_json::to_value(&answer).unwrap_or(json!({})));
                let text = format!("{}\n\n(trace id {})", answer.answer, answer.trace_id);
                result.content = vec![ContentBlock::text(text)];
                result
            }
            Err(e) => error(e),
        }
    }
}

// The generated handler methods include an `async fn` that only returns a ready value.
#[expect(
    clippy::unused_async_trait_impl,
    reason = "generated by rmcp's tool_handler macro"
)]
#[tool_handler(
    name = "docs-rag",
    instructions = "Documentation of the Awesome Testing training stack (awesome-localstack and its services) at the versions the stack runs. ask returns a complete, cited answer. To reason yourself instead: search_docs finds documents and lines, read_document reads a document or one section, list_sources shows what is there. Cite as [repo/path@version] or [repo/path#anchor@version]."
)]
impl ServerHandler for DocsServer {}

/// Serves MCP on stdin and stdout until the client disconnects.
pub async fn serve_stdio(server: DocsServer) -> Result<(), String> {
    use rmcp::ServiceExt as _;
    let running = server
        .serve(rmcp::transport::stdio())
        .await
        .map_err(|e| e.to_string())?;
    running.waiting().await.map_err(|e| e.to_string())?;
    Ok(())
}
