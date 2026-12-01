//! The Messages API client the evaluation's judge uses, against a fake API (wiremock): the
//! request headers, retries on overload, and a rejected key that is named but never shown.

use std::time::Duration;

use docs_rag_rs::llm::anthropic::{API_VERSION, AnthropicClient};
use docs_rag_rs::llm::{LlmError, Provider};
use serde_json::json;
use wiremock::matchers::{header, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

const KEY: &str = "test-key-not-a-real-one";

fn client(server: &MockServer) -> AnthropicClient {
    let mut env = std::collections::HashMap::new();
    env.insert("ANTHROPIC_API_KEY".to_owned(), KEY.to_owned());
    env.insert("ANTHROPIC_BASE_URL".to_owned(), server.uri());
    env.insert("RAG_MAX_RETRIES".to_owned(), "2".to_owned());
    let config = docs_rag_rs::config::Config::from_map(&env).unwrap().llm;
    AnthropicClient::new(&config)
        .unwrap()
        .with_initial_backoff(Duration::from_millis(5))
}

fn ok() -> ResponseTemplate {
    ResponseTemplate::new(200).set_body_json(json!({
        "model": "claude-haiku-5-5", "stop_reason": "end_turn",
        "content": [{"type": "text", "text": "{}"}], "usage": {"input_tokens": 1, "output_tokens": 1}
    }))
}

#[tokio::test]
async fn overload_is_retried_with_the_key_and_version_headers() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/messages"))
        .respond_with(ResponseTemplate::new(529).set_body_json(
            json!({"type": "error", "error": {"type": "overloaded_error", "message": "busy"}}),
        ))
        .up_to_n_times(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/v1/messages"))
        .and(header("x-api-key", KEY))
        .and(header("anthropic-version", API_VERSION))
        .respond_with(ok())
        .mount(&server)
        .await;
    let response = client(&server)
        .messages(&json!({"model": "claude-haiku-5-5", "messages": []}))
        .await
        .unwrap();
    assert_eq!(response["stop_reason"], "end_turn");
    assert_eq!(server.received_requests().await.unwrap().len(), 2);
}

#[tokio::test]
async fn a_rejected_key_is_named_and_not_shown() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(401).set_body_json(
            json!({"type": "error", "error": {"type": "authentication_error", "message": "invalid x-api-key"}}),
        ))
        .mount(&server)
        .await;
    let error = client(&server)
        .messages(&json!({"model": "claude-haiku-5-5", "messages": []}))
        .await
        .unwrap_err();
    assert!(
        matches!(error, LlmError::Rejected { status: 401, .. }),
        "{error}"
    );
    let shown = error.to_string();
    assert!(
        shown.contains("ANTHROPIC_API_KEY") && !shown.contains(KEY),
        "{shown}"
    );
    assert_eq!(
        server.received_requests().await.unwrap().len(),
        1,
        "never retried"
    );
}
