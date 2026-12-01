//! The MCP server driven by rmcp's own client over an in-process transport, on the fixture
//! knowledge base: the tool list, the keyless tools, tool errors, and `ask` in mock mode, without
//! a credential and through a fake `claude`.

#![cfg(unix)]

mod common;

use std::path::Path;

use docs_rag_rs::config::LlmConfig;
use docs_rag_rs::mcp::DocsServer;
use rmcp::model::{CallToolRequestParams, CallToolResult};
use rmcp::service::RunningService;
use rmcp::{RoleClient, ServiceExt};
use serde_json::{Value, json};

async fn connect(dir: &Path, config: LlmConfig) -> RunningService<RoleClient, ()> {
    let (kb, _) = common::build(dir);
    let (server_io, client_io) = tokio::io::duplex(64 * 1024);
    let server = DocsServer::new(kb, config);
    tokio::spawn(async move {
        let running = server.serve(server_io).await.expect("server starts");
        let _ = running.waiting().await;
    });
    ().serve(client_io).await.expect("client connects")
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
    let dir = common::scratch("mcp-list");
    let client = connect(&dir, common::llm_config(&[])).await;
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
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn the_keyless_tools_search_read_and_list() {
    let dir = common::scratch("mcp-tools");
    let client = connect(&dir, common::llm_config(&[])).await;
    let found = text(&call(&client, "search_docs", json!({"query": "EVENTS_TRANSPORT"})).await);
    assert!(
        found.contains("cite as [stack/docs/EVENTS.md#transport@v2.0.0]"),
        "{found}"
    );
    let none = call(&client, "search_docs", json!({"query": "kubernetes helm"})).await;
    assert_eq!(text(&none), "No document matches.");

    let read = text(
        &call(
            &client,
            "read_document",
            json!({"repo": "pay", "path": "README.md", "anchor": "#refunds"}),
        )
        .await,
    );
    assert_eq!(
        read,
        "cite as [pay/README.md#refunds@v1.1.0]\n\n## Refunds\n\nRefunds travel over the event feed."
    );
    let sources = text(&call(&client, "list_sources", json!({})).await);
    assert!(
        sources.contains("- stack @ v2.0.0 (4 documents"),
        "{sources}"
    );
    let documents = text(&call(&client, "list_sources", json!({"repo": "pay"})).await);
    assert_eq!(
        documents,
        "- README.md: Payments (#payments, #test-cards, #refunds)\n"
    );
    client.cancel().await.unwrap();
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn bad_arguments_are_tool_errors_not_protocol_errors() {
    let dir = common::scratch("mcp-errors");
    let client = connect(&dir, common::llm_config(&[])).await;
    let missing = call(
        &client,
        "read_document",
        json!({"repo": "stack", "path": "docs/NOPE.md"}),
    )
    .await;
    assert_eq!(missing.is_error, Some(true));
    assert_eq!(
        text(&missing),
        "Error: no document stack/docs/NOPE.md in the knowledge base"
    );
    let limit = call(
        &client,
        "search_docs",
        json!({"query": "feed", "limit": 50}),
    )
    .await;
    assert_eq!(
        text(&limit),
        "Error: `limit` must be an integer from 1 to 20"
    );
    let unknown = call(&client, "list_sources", json!({"repo": "nope"})).await;
    assert_eq!(
        text(&unknown),
        "Error: no repository named \"nope\" is in the knowledge base"
    );
    client.cancel().await.unwrap();
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn ask_in_mock_mode_quotes_lines_without_a_key() {
    let dir = common::scratch("mcp-mock");
    let client = connect(&dir, common::llm_config(&[("RAG_MODE", "mock")])).await;
    let result = call(
        &client,
        "ask",
        json!({"question": "Which code completes 3-D Secure?"}),
    )
    .await;
    assert_eq!(result.is_error, Some(false));
    let body = text(&result);
    assert!(body.contains("[pay/README.md#test-cards@v1.1.0]"), "{body}");
    let structured = result.structured_content.unwrap();
    assert_eq!(structured["mode"], "mock");
    assert_eq!(structured["refused"], false);
    assert_eq!(structured["trace_id"].as_str().unwrap().len(), 32);
    client.cancel().await.unwrap();
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn ask_runs_the_harness_and_names_a_missing_key() {
    let dir = common::scratch("mcp-ask");
    std::fs::create_dir_all(&dir).unwrap();
    let script = common::fake_claude(
        &dir,
        &common::result_event("Code 123456 [pay/README.md#test-cards@v1.1.0].", false),
    );
    let client = connect(
        &dir,
        common::llm_config(&[
            ("ANTHROPIC_API_KEY", "test-key-not-a-real-one"),
            ("RAG_HARNESS_CLAUDE", &script.display().to_string()),
        ]),
    )
    .await;
    let result = call(&client, "ask", json!({"question": "3-D Secure code?"})).await;
    assert_eq!(result.is_error, Some(false), "{}", text(&result));
    assert!(text(&result).starts_with("Code 123456 [pay/README.md#test-cards@v1.1.0]."));
    let structured = result.structured_content.unwrap();
    assert_eq!(structured["consulted"], json!(["pay/README.md"]));
    assert_eq!(structured["cost_usd"], 0.042);
    client.cancel().await.unwrap();

    let other = common::scratch("mcp-nokey");
    let script = common::fake_claude(
        &other,
        &common::result_event("Not logged in · Please run /login", true),
    );
    let client = connect(
        &other,
        common::llm_config(&[("RAG_HARNESS_CLAUDE", &script.display().to_string())]),
    )
    .await;
    let result = call(&client, "ask", json!({"question": "?"})).await;
    assert_eq!(result.is_error, Some(true));
    assert!(
        text(&result).starts_with("Error: ANTHROPIC_API_KEY is not set"),
        "{}",
        text(&result)
    );
    let search = call(&client, "search_docs", json!({"query": "feed"})).await;
    assert_eq!(
        search.is_error,
        Some(false),
        "the keyless tools keep working"
    );
    client.cancel().await.unwrap();
    std::fs::remove_dir_all(dir).unwrap();
    std::fs::remove_dir_all(other).unwrap();
}
