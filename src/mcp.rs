//! The MCP server (stdio): the retrieval tools, so the student's own agent (Claude Code,
//! Cursor) does the reasoning, and `ask` for a complete answer from this service.
//!
//! The retrieval tools need no key. `ask` follows `RAG_MODE`: in `llm` mode without
//! `ANTHROPIC_API_KEY` it returns a tool error naming the variable, and the server keeps
//! serving the other tools.

use std::sync::Arc;

use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::{CallToolResult, ContentBlock};
use rmcp::schemars::JsonSchema;
use rmcp::{ServerHandler, tool, tool_handler, tool_router};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::agent::{self, PgLibrary};
use crate::config::{LlmConfig, Mode};
use crate::llm::anthropic::AnthropicClient;

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct SearchArgs {
    /// Words or identifiers to look for (config keys, event names and paths work well).
    pub query: String,
    /// Only this repository, as `list_sources` names it.
    #[serde(default)]
    pub repo: Option<String>,
    /// How many chunks, 1 to 20 (default 8).
    #[serde(default)]
    pub limit: Option<u32>,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct ReadArgs {
    /// The repository, as `list_sources` names it.
    pub repo: String,
    /// Path inside the repository, e.g. `docs/EVENT_FEED.md`.
    pub path: String,
    /// Optional: part of a heading, or an anchor, to read only matching sections.
    #[serde(default)]
    pub heading: Option<String>,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct ListArgs {
    /// With a repository, list its documents instead of the repositories.
    #[serde(default)]
    pub repo: Option<String>,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct AskArgs {
    /// The question about the stack.
    pub question: String,
}

#[derive(Clone)]
pub struct DocsServer {
    library: PgLibrary,
    config: Arc<LlmConfig>,
}

impl DocsServer {
    pub fn new(library: PgLibrary, config: LlmConfig) -> Self {
        Self {
            library,
            config: Arc::new(config),
        }
    }

    async fn retrieval(&self, name: &str, input: Value) -> CallToolResult {
        match agent::call_tool(&self.library, self.config.top_k, name, &input).await {
            Ok(text) => CallToolResult::success(vec![ContentBlock::text(text)]),
            Err(error) => {
                CallToolResult::error(vec![ContentBlock::text(format!("Error: {error}"))])
            }
        }
    }
}

fn args(value: &impl Serialize) -> Value {
    serde_json::to_value(value).unwrap_or(Value::Null)
}

#[tool_router]
impl DocsServer {
    #[tool(
        description = "Full-text search over the stack's documentation (Markdown sections, Compose services, OpenAPI paths and schemas). Returns the best chunks, each with the citation to use.",
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    async fn search_docs(&self, Parameters(input): Parameters<SearchArgs>) -> CallToolResult {
        self.retrieval("search_docs", args(&input)).await
    }

    #[tool(
        description = "Reads one document of the stack's documentation, or only the sections whose heading contains `heading`, with the citation of each section.",
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    async fn read_document(&self, Parameters(input): Parameters<ReadArgs>) -> CallToolResult {
        self.retrieval("read_document", args(&input)).await
    }

    #[tool(
        description = "Lists the indexed repositories and their versions; with `repo`, that repository's documents.",
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    async fn list_sources(&self, Parameters(input): Parameters<ListArgs>) -> CallToolResult {
        self.retrieval("list_sources", args(&input)).await
    }

    #[tool(
        description = "Answers a question about the stack with citations, using this service's own model loop (needs ANTHROPIC_API_KEY in llm mode; in mock mode it quotes the best chunks). The result also carries the retrieved chunks, tool calls, token usage and a trace id.",
        annotations(read_only_hint = true, open_world_hint = true)
    )]
    async fn ask(&self, Parameters(input): Parameters<AskArgs>) -> CallToolResult {
        let provider = match self.config.mode {
            Mode::Mock => None,
            Mode::Llm => match AnthropicClient::new(&self.config) {
                Ok(client) => Some(client),
                Err(error) => {
                    return CallToolResult::error(vec![ContentBlock::text(format!(
                        "Error: {error}"
                    ))]);
                }
            },
        };
        match agent::ask(
            provider.as_ref(),
            &self.library,
            &self.config,
            &input.question,
        )
        .await
        {
            Ok(answer) => {
                let mut result =
                    CallToolResult::structured(serde_json::to_value(&answer).unwrap_or(json!({})));
                let text = format!("{}\n\n(trace id {})", answer.answer, answer.trace_id);
                result.content = vec![ContentBlock::text(text)];
                result
            }
            Err(error) => {
                CallToolResult::error(vec![ContentBlock::text(format!("Error: {error}"))])
            }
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
    instructions = "Documentation of the Awesome Testing training stack (awesome-localstack and its services), indexed at the versions the stack runs. Use search_docs to find chunks, read_document to read a document or one section, list_sources to see what is indexed. Cite answers with the chunk citations, e.g. [repo/path#anchor@version]. ask returns a complete, cited answer from this service instead."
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
