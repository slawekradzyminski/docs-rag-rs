//! The MCP server driven by rmcp's own client over an in-process transport, against a real
//! PostgreSQL index: the tool list, each retrieval tool, tool errors, and `ask` in mock mode,
//! in llm mode without a key and in llm mode against a fake Messages API.

mod common;

use std::collections::HashMap;

use docs_rag_rs::agent::PgLibrary;
use docs_rag_rs::config::{Config, LlmConfig};
use docs_rag_rs::corpus::{self, Kind, RepoSpec, Source};
use docs_rag_rs::index;
use docs_rag_rs::mcp::DocsServer;
use rmcp::model::{CallToolRequestParams, CallToolResult};
use rmcp::service::RunningService;
use rmcp::{RoleClient, ServiceExt};
use serde_json::{Value, json};
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

fn corpus() -> Vec<Source> {
    let document = |path: &str, text: &str| corpus::Document {
        path: path.into(),
        kind: Kind::Markdown,
        parsed: corpus::chunk::markdown(text, path),
    };
    vec![Source {
        spec: RepoSpec {
            name: "stack".into(),
            url: "https://example.test/stack.git".into(),
            git_ref: "v2.0.0".into(),
            include: vec![],
            exclude: vec![],
        },
        commit: "0123456789abcdef0123456789abcdef01234567".into(),
        version: "v2.0.0".into(),
        documents: vec![
            document(
                "docs/EVENTS.md",
                "# Events\n\nCommerce events.\n\n## Transport\n\nSet `EVENTS_TRANSPORT` to `feed` (default) or `broker`.\n",
            ),
            document(
                "docs/CARDS.md",
                "# Test cards\n\nCard 4000 0000 0000 3220 needs 3-D Secure with the code 123456.\n",
            ),
        ],
        refused: vec![],
        skipped: vec![],
    }]
}

fn llm_config(pairs: &[(&str, &str)]) -> LlmConfig {
    let env: HashMap<String, String> = pairs
        .iter()
        .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
        .collect();
    Config::from_map(&env).unwrap().llm
}

/// A connected client, or `None` when the database tests are skipped.
async fn connect(config: LlmConfig) -> Option<RunningService<RoleClient, ()>> {
    let pool = common::migrated_pool().await?;
    index::replace(&pool, &corpus()).await.unwrap();
    let (server_io, client_io) = tokio::io::duplex(64 * 1024);
    let server = DocsServer::new(PgLibrary(pool), config);
    tokio::spawn(async move {
        let running = server.serve(server_io).await.expect("server starts");
        let _ = running.waiting().await;
    });
    Some(().serve(client_io).await.expect("client connects"))
}

async fn call(
    client: &RunningService<RoleClient, ()>,
    name: &'static str,
    arguments: Value,
) -> CallToolResult {
    let arguments = arguments.as_object().cloned().unwrap_or_default();
    client
        .call_tool(CallToolRequestParams::new(name).with_arguments(arguments))
        .await
        .expect("tool call")
}

fn text(result: &CallToolResult) -> String {
    result
        .content
        .iter()
        .filter_map(|c| c.as_text().map(|t| t.text.clone()))
        .collect::<Vec<_>>()
        .join("\n")
}

#[tokio::test]
async fn the_server_lists_four_read_only_tools() {
    let Some(client) = connect(llm_config(&[])).await else {
        return;
    };
    let info = client.peer_info().expect("server info");
    assert_eq!(info.server_info.as_ref().unwrap().name, "docs-rag");
    assert!(
        info.instructions
            .as_deref()
            .unwrap()
            .contains("search_docs")
    );
    let mut tools = client.list_all_tools().await.unwrap();
    tools.sort_by(|a, b| a.name.cmp(&b.name));
    let names: Vec<&str> = tools.iter().map(|t| t.name.as_ref()).collect();
    assert_eq!(
        names,
        ["ask", "list_sources", "read_document", "search_docs"]
    );
    let search = tools.iter().find(|t| t.name == "search_docs").unwrap();
    assert_eq!(search.input_schema["required"], json!(["query"]));
    assert!(
        tools
            .iter()
            .all(|t| t.annotations.as_ref().unwrap().read_only_hint == Some(true))
    );
    client.cancel().await.unwrap();
}

#[tokio::test]
async fn search_docs_returns_chunks_with_citations() {
    let Some(client) = connect(llm_config(&[])).await else {
        return;
    };
    let result = call(&client, "search_docs", json!({"query": "EVENTS_TRANSPORT"})).await;
    assert_eq!(result.is_error, Some(false));
    let body = text(&result);
    assert!(
        body.contains("cite as [stack/docs/EVENTS.md#transport@v2.0.0]"),
        "{body}"
    );
    let none = call(&client, "search_docs", json!({"query": "kubernetes helm"})).await;
    assert_eq!(text(&none), "No chunks match \"kubernetes helm\".");
    client.cancel().await.unwrap();
}

#[tokio::test]
async fn read_document_and_list_sources() {
    let Some(client) = connect(llm_config(&[])).await else {
        return;
    };
    let read = call(
        &client,
        "read_document",
        json!({"repo": "stack", "path": "docs/EVENTS.md", "heading": "transport"}),
    )
    .await;
    let body = text(&read);
    assert!(
        body.starts_with("stack/docs/EVENTS.md, 1 sections:"),
        "{body}"
    );
    assert!(body.contains("`feed` (default)"));

    let sources = text(&call(&client, "list_sources", json!({})).await);
    assert!(
        sources.contains("- stack @ v2.0.0 (2 documents)"),
        "{sources}"
    );
    let documents = text(&call(&client, "list_sources", json!({"repo": "stack"})).await);
    assert!(
        documents.contains("- docs/CARDS.md: Test cards"),
        "{documents}"
    );
    client.cancel().await.unwrap();
}

#[tokio::test]
async fn bad_arguments_are_tool_errors_not_protocol_errors() {
    let Some(client) = connect(llm_config(&[])).await else {
        return;
    };
    let missing = call(
        &client,
        "read_document",
        json!({"repo": "stack", "path": "docs/NOPE.md"}),
    )
    .await;
    assert_eq!(missing.is_error, Some(true));
    assert!(text(&missing).starts_with("Error: no document stack/docs/NOPE.md"));
    let limit = call(
        &client,
        "search_docs",
        json!({"query": "feed", "limit": 50}),
    )
    .await;
    assert_eq!(limit.is_error, Some(true));
    assert_eq!(
        text(&limit),
        "Error: `limit` must be an integer from 1 to 20"
    );
    let unknown = call(&client, "list_sources", json!({"repo": "nope"})).await;
    assert_eq!(
        text(&unknown),
        "Error: no repository named \"nope\" is indexed"
    );
    client.cancel().await.unwrap();
}

#[tokio::test]
async fn ask_in_mock_mode_quotes_chunks_without_a_key() {
    let Some(client) = connect(llm_config(&[("RAG_MODE", "mock")])).await else {
        return;
    };
    let result = call(
        &client,
        "ask",
        json!({"question": "Which code completes 3-D Secure?"}),
    )
    .await;
    assert_eq!(result.is_error, Some(false));
    let body = text(&result);
    assert!(
        body.contains("[stack/docs/CARDS.md#test-cards@v2.0.0]"),
        "{body}"
    );
    let structured = result.structured_content.unwrap();
    assert_eq!(structured["mode"], "mock");
    assert_eq!(structured["refused"], false);
    assert_eq!(structured["trace_id"].as_str().unwrap().len(), 32);
    client.cancel().await.unwrap();
}

#[tokio::test]
async fn ask_in_llm_mode_without_a_key_names_the_variable() {
    let Some(client) = connect(llm_config(&[])).await else {
        return;
    };
    let result = call(&client, "ask", json!({"question": "?"})).await;
    assert_eq!(result.is_error, Some(true));
    assert!(text(&result).starts_with("Error: ANTHROPIC_API_KEY is not set"));
    // The retrieval tools keep working.
    let search = call(&client, "search_docs", json!({"query": "feed"})).await;
    assert_eq!(search.is_error, Some(false));
    client.cancel().await.unwrap();
}

#[tokio::test]
async fn ask_in_llm_mode_runs_the_agent() {
    let api = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/messages"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "id": "msg", "type": "message", "role": "assistant", "model": "claude-sonnet-5-5",
            "stop_reason": "end_turn",
            "content": [{"type": "text", "text": "The documentation does not cover this question."}],
            "usage": {"input_tokens": 10, "output_tokens": 5}
        })))
        .mount(&api)
        .await;
    let uri = api.uri();
    let Some(client) = connect(llm_config(&[
        ("ANTHROPIC_API_KEY", "test-key"),
        ("ANTHROPIC_BASE_URL", &uri),
    ]))
    .await
    else {
        return;
    };
    let result = call(&client, "ask", json!({"question": "Helm?"})).await;
    assert_eq!(result.is_error, Some(false));
    assert!(text(&result).starts_with("The documentation does not cover this question."));
    let structured = result.structured_content.unwrap();
    assert_eq!(structured["refused"], true);
    assert_eq!(structured["usage"]["input_tokens"], 10);
    client.cancel().await.unwrap();
}
