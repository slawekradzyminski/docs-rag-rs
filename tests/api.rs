//! The HTTP API on a real PostgreSQL index: search, sources, ask (mock, llm with a fake
//! Messages API, llm without a key) and input validation.

mod common;

use std::collections::HashMap;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use docs_rag_rs::api::{AppState, router};
use docs_rag_rs::config::Config;
use docs_rag_rs::corpus::{self, Kind, RepoSpec, Source};
use docs_rag_rs::index;
use http_body_util::BodyExt;
use serde_json::{Value, json};
use tower::ServiceExt;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

fn corpus() -> Vec<Source> {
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
        documents: vec![corpus::Document {
            path: "docs/CARDS.md".into(),
            kind: Kind::Markdown,
            parsed: corpus::chunk::markdown(
                "# Test cards\n\nCard 4000 0000 0000 3220 needs 3-D Secure with the code 123456.\n",
                "docs/CARDS.md",
            ),
        }],
        refused: vec![],
        skipped: vec![],
    }]
}

async fn app(pairs: &[(&str, &str)]) -> Option<axum::Router> {
    let pool = common::migrated_pool().await?;
    index::replace(&pool, &corpus()).await.unwrap();
    let env: HashMap<String, String> = pairs
        .iter()
        .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
        .collect();
    Some(router(AppState::new(
        pool,
        Config::from_map(&env).unwrap().llm,
    )))
}

async fn send(app: &axum::Router, request: Request<Body>) -> (StatusCode, Value) {
    let response = app.clone().oneshot(request).await.unwrap();
    let status = response.status();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

fn get(uri: &str) -> Request<Body> {
    Request::get(uri).body(Body::empty()).unwrap()
}

fn post(body: &Value) -> Request<Body> {
    Request::post("/ask")
        .header("content-type", "application/json")
        .body(Body::from(body.to_string()))
        .unwrap()
}

#[tokio::test]
async fn search_and_sources() {
    let Some(app) = app(&[]).await else { return };
    let (status, body) = send(&app, get("/search?q=3-D%20Secure%20code&k=3")).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        body["hits"][0]["citation"],
        "stack/docs/CARDS.md#test-cards@v2.0.0"
    );
    assert!(body["hits"][0]["score"].as_f64().unwrap() > 0.0);
    let (status, body) = send(&app, get("/sources")).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["sources"][0]["repo"], "stack");
    assert_eq!(body["sources"][0]["version"], "v2.0.0");
}

#[tokio::test]
async fn bad_input_is_a_400() {
    let Some(app) = app(&[]).await else { return };
    for (request, message) in [
        (get("/search"), "the query parameter q is required"),
        (get("/search?q=x&k=0"), "k must be from 1 to 50"),
        (
            post(&json!({"question": "  "})),
            "question must not be empty",
        ),
        (
            post(&json!({"question": "x", "mode": "fast"})),
            "mode must be llm or mock",
        ),
        (
            post(&json!({"question": "x", "strategy": "magic"})),
            "strategy must be agentic or single-shot",
        ),
        (
            post(&json!({"question": "x", "strategy": "full-context"})),
            "strategy must be agentic or single-shot",
        ),
        (
            post(&json!({"question": "x".repeat(4001)})),
            "question is longer than 4000 characters",
        ),
    ] {
        let (status, body) = send(&app, request).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(body["error"], message);
    }
    let (status, body) = send(&app, post(&json!({"query": "x"}))).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(
        body["error"].as_str().unwrap().contains("unknown field"),
        "{body}"
    );
}

#[tokio::test]
async fn ask_in_mock_mode() {
    let Some(app) = app(&[("RAG_MODE", "mock")]).await else {
        return;
    };
    let (status, body) = send(
        &app,
        post(&json!({"question": "Which code completes 3-D Secure?"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["mode"], "mock");
    assert_eq!(body["refused"], false);
    assert!(
        body["answer"]
            .as_str()
            .unwrap()
            .contains("[stack/docs/CARDS.md#test-cards@v2.0.0]")
    );
    assert_eq!(body["trace_id"].as_str().unwrap().len(), 32);
}

#[tokio::test]
async fn ask_in_llm_mode_without_a_key_is_a_503_and_mock_still_works() {
    let Some(app) = app(&[]).await else { return };
    let (status, body) = send(&app, post(&json!({"question": "Cards?"}))).await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert!(
        body["error"]
            .as_str()
            .unwrap()
            .starts_with("ANTHROPIC_API_KEY is not set")
    );
    let (status, _) = send(&app, post(&json!({"question": "Cards?", "mode": "mock"}))).await;
    assert_eq!(status, StatusCode::OK);
}

#[tokio::test]
async fn ask_in_llm_mode_answers_and_reports_upstream_failures() {
    let api = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/messages"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "id": "m", "type": "message", "role": "assistant", "model": "claude-sonnet-5-5",
            "stop_reason": "end_turn",
            "content": [{"type": "text", "text": "The documentation does not cover this question."}],
            "usage": {"input_tokens": 7, "output_tokens": 3}
        })))
        .up_to_n_times(1)
        .mount(&api)
        .await;
    Mock::given(method("POST"))
        .and(path("/v1/messages"))
        .respond_with(ResponseTemplate::new(401).set_body_json(
            json!({"type": "error", "error": {"type": "authentication_error", "message": "invalid x-api-key"}}),
        ))
        .mount(&api)
        .await;
    let uri = api.uri();
    let Some(app) = app(&[
        ("ANTHROPIC_API_KEY", "test-key"),
        ("ANTHROPIC_BASE_URL", &uri),
    ])
    .await
    else {
        return;
    };
    let (status, body) = send(&app, post(&json!({"question": "Helm?"}))).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["refused"], true);
    assert_eq!(body["usage"]["input_tokens"], 7);
    let (status, body) = send(&app, post(&json!({"question": "Helm?"}))).await;
    assert_eq!(status, StatusCode::BAD_GATEWAY);
    assert_eq!(
        body["error"],
        "the Anthropic API rejected ANTHROPIC_API_KEY (401 authentication_error): check the key"
    );
}
