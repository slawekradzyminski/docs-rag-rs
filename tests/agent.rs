//! The answering loop against a fake Messages API (wiremock) and an in-memory library: tool
//! calls in sequence, the round limit, citation checking, refusals, malformed tool input, API
//! errors mid-loop, retries, the request shape, and the mock, single-shot and full-context
//! strategies.

use std::collections::VecDeque;
use std::sync::Mutex;
use std::time::Duration;

use docs_rag_rs::agent::{self, Library};
use docs_rag_rs::config::{Config, LlmConfig, Mode, Strategy};
use docs_rag_rs::index::{Hit, SourceInfo, citation};
use docs_rag_rs::llm::LlmError;
use docs_rag_rs::llm::anthropic::{AnthropicClient, FALLBACK_BETA};
use serde_json::{Value, json};
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, Request, Respond, ResponseTemplate};

const KEY: &str = "test-key-not-a-real-one";

fn hit(repo: &str, path: &str, anchor: &str, heading: &str, content: &str) -> Hit {
    Hit {
        chunk_id: 0,
        repo: repo.into(),
        path: path.into(),
        title: path.into(),
        heading_path: vec![heading.into()],
        anchor: anchor.into(),
        version: "v1".into(),
        citation: citation(repo, path, anchor, "v1"),
        content: content.into(),
        token_count: 50,
        score: 0.5,
        text_rank: Some(1),
        identifier_rank: None,
    }
}

struct FakeLibrary {
    chunks: Vec<Hit>,
}

impl FakeLibrary {
    fn new() -> Self {
        Self {
            chunks: vec![
                hit(
                    "pay",
                    "README.md",
                    "test-cards",
                    "Test cards",
                    "Card 4000 0000 0000 3220 requires 3-D Secure; the code is 123456.",
                ),
                hit(
                    "stack",
                    "docs/EVENTS.md",
                    "transport",
                    "Transport",
                    "EVENTS_TRANSPORT is feed by default, or broker.",
                ),
                hit(
                    "stack",
                    "docs/EVENTS.md",
                    "refunds",
                    "Refunds",
                    "Refunds travel over the event feed as card-refund.requested.",
                ),
            ],
        }
    }
}

#[expect(
    clippy::unused_async_trait_impl,
    reason = "the trait is async; the fake answers at once"
)]
impl Library for FakeLibrary {
    async fn search(
        &self,
        query: &str,
        repo: Option<&str>,
        limit: usize,
    ) -> Result<Vec<Hit>, String> {
        let words: Vec<String> = query
            .split_whitespace()
            .map(str::to_lowercase)
            .filter(|w| w.len() > 3)
            .collect();
        Ok(self
            .chunks
            .iter()
            .filter(|h| repo.is_none_or(|r| r == h.repo))
            .filter(|h| {
                let content = h.content.to_lowercase();
                words.iter().any(|w| content.contains(w.as_str()))
            })
            .take(limit)
            .cloned()
            .collect())
    }

    async fn read_document(
        &self,
        repo: &str,
        path: &str,
        heading: Option<&str>,
    ) -> Result<Vec<Hit>, String> {
        Ok(self
            .chunks
            .iter()
            .filter(|h| h.repo == repo && h.path == path)
            .filter(|h| {
                heading.is_none_or(|x| h.heading_path[0].to_lowercase().contains(&x.to_lowercase()))
            })
            .cloned()
            .collect())
    }

    async fn sources(&self) -> Result<Vec<SourceInfo>, String> {
        Ok(["pay", "stack"]
            .iter()
            .map(|repo| SourceInfo {
                repo: (*repo).into(),
                url: String::new(),
                git_ref: "v1".into(),
                commit: "c".into(),
                version: "v1".into(),
                documents: 1,
                chunks: 1,
                ingested_at: String::new(),
            })
            .collect())
    }

    async fn documents(&self, repo: &str) -> Result<Vec<(String, String)>, String> {
        Ok(self
            .chunks
            .iter()
            .filter(|h| h.repo == repo)
            .map(|h| (h.path.clone(), h.title.clone()))
            .collect())
    }

    async fn all_chunks(&self) -> Result<Vec<Hit>, String> {
        Ok(self.chunks.clone())
    }
}

/// Answers each request with the next scripted response.
struct Script(Mutex<VecDeque<ResponseTemplate>>);

impl Respond for Script {
    fn respond(&self, _: &Request) -> ResponseTemplate {
        self.0
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or_else(|| ResponseTemplate::new(500).set_body_string("script exhausted"))
    }
}

fn message(stop_reason: &str, content: Value) -> ResponseTemplate {
    let mut body = json!({
        "id": "msg_test",
        "type": "message",
        "role": "assistant",
        "model": "claude-sonnet-5-5",
        "stop_reason": stop_reason,
        "usage": {"input_tokens": 100, "output_tokens": 20, "cache_read_input_tokens": 50, "cache_creation_input_tokens": 0}
    });
    body["content"] = content;
    ResponseTemplate::new(200).set_body_json(body)
}

fn tool_use(id: &str, name: &str, input: Value) -> ResponseTemplate {
    let mut content = json!([
        {"type": "thinking", "thinking": "", "signature": format!("sig-{id}")},
        {"type": "text", "text": "Let me look."},
        {"type": "tool_use", "id": id, "name": name}
    ]);
    content[2]["input"] = input;
    message("tool_use", content)
}

fn final_text(text: &str) -> ResponseTemplate {
    message("end_turn", json!([{"type": "text", "text": text}]))
}

fn api_error(status: u16, kind: &str) -> ResponseTemplate {
    ResponseTemplate::new(status).set_body_json(json!({
        "type": "error",
        "error": {"type": kind, "message": format!("{kind} from the fake")}
    }))
}

async fn fake_api(responses: Vec<ResponseTemplate>) -> MockServer {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/messages"))
        .respond_with(Script(Mutex::new(responses.into())))
        .mount(&server)
        .await;
    server
}

fn config(server: &MockServer, extra: &[(&str, &str)]) -> LlmConfig {
    let mut env: std::collections::HashMap<String, String> =
        [("ANTHROPIC_API_KEY", KEY), ("RAG_MAX_RETRIES", "2")]
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect();
    env.insert("ANTHROPIC_BASE_URL".into(), server.uri());
    for (k, v) in extra {
        env.insert((*k).to_owned(), (*v).to_owned());
    }
    Config::from_map(&env).unwrap().llm
}

fn client(config: &LlmConfig) -> AnthropicClient {
    AnthropicClient::new(config)
        .unwrap()
        .with_initial_backoff(Duration::from_millis(5))
}

async fn bodies(server: &MockServer) -> Vec<Value> {
    server
        .received_requests()
        .await
        .unwrap()
        .iter()
        .map(|r| serde_json::from_slice(&r.body).unwrap())
        .collect()
}

async fn ask(config: &LlmConfig, question: &str) -> Result<agent::Answer, agent::AgentError> {
    let provider = client(config);
    agent::ask(Some(&provider), &FakeLibrary::new(), config, question).await
}

#[tokio::test]
async fn tool_calls_run_in_sequence_and_the_answer_cites_what_they_found() {
    let server = fake_api(vec![
        tool_use("t1", "search_docs", json!({"query": "3-D Secure code"})),
        tool_use("t2", "read_document", json!({"repo": "stack", "path": "docs/EVENTS.md", "heading": "refunds"})),
        final_text("The code is 123456 [pay/README.md#test-cards@v1]. Refunds use the feed [stack/docs/EVENTS.md#refunds@v1]."),
    ])
    .await;
    let config = config(&server, &[]);
    let answer = ask(&config, "Which code completes 3-D Secure?")
        .await
        .unwrap();

    assert!(!answer.refused, "{answer:?}");
    assert_eq!(
        answer.answer,
        "The code is 123456 [pay/README.md#test-cards@v1]. Refunds use the feed [stack/docs/EVENTS.md#refunds@v1]."
    );
    assert_eq!(answer.rounds, 2);
    assert_eq!(answer.tool_calls.len(), 2);
    assert_eq!(answer.tool_calls[0].name, "search_docs");
    assert_eq!(answer.tool_calls[1].results, 1);
    assert!(answer.citations.iter().all(|c| c.verified));
    assert_eq!(answer.usage.input_tokens, 300);
    assert_eq!(answer.usage.cache_read_input_tokens, 150);
    assert_eq!(answer.trace_id.len(), 32);
    assert_eq!(answer.mode, Mode::Llm);

    let bodies = bodies(&server).await;
    assert_eq!(bodies.len(), 3);
    let messages = bodies[2]["messages"].as_array().unwrap();
    assert_eq!(messages.len(), 5);
    // The assistant turns go back unchanged, thinking blocks included.
    assert_eq!(messages[1]["content"][0]["signature"], "sig-t1");
    assert_eq!(messages[2]["content"][0]["type"], "tool_result");
    assert_eq!(messages[2]["content"][0]["tool_use_id"], "t1");
    let result = messages[2]["content"][0]["content"].as_str().unwrap();
    assert!(
        result.contains("cite as [pay/README.md#test-cards@v1]"),
        "{result}"
    );
    assert_eq!(messages[4]["content"][0]["tool_use_id"], "t2");
}

#[tokio::test]
async fn the_request_carries_the_key_version_caching_and_no_sampling_parameters() {
    let server = fake_api(vec![final_text("No."), final_text("No.")]).await;
    let config = config(&server, &[]);
    ask(&config, "Anything?").await.unwrap();
    let request = &server.received_requests().await.unwrap()[0];
    assert_eq!(request.headers.get("x-api-key").unwrap(), KEY);
    assert_eq!(
        request.headers.get("anthropic-version").unwrap(),
        "2026-10-21"
    );
    assert_eq!(
        request.headers.get("anthropic-beta").unwrap(),
        FALLBACK_BETA
    );
    let body: Value = serde_json::from_slice(&request.body).unwrap();
    assert_eq!(body["model"], "claude-sonnet-5-5");
    assert_eq!(body["fallbacks"], "default");
    assert_eq!(body["output_config"]["effort"], "medium");
    assert_eq!(body["tool_choice"]["type"], "auto");
    assert_eq!(body["system"][0]["cache_control"]["type"], "ephemeral");
    assert_eq!(body["cache_control"]["type"], "ephemeral");
    assert!(
        body["system"][0]["text"]
            .as_str()
            .unwrap()
            .contains("- pay @ v1")
    );
    for field in ["temperature", "top_p", "top_k", "thinking"] {
        assert!(body.get(field).is_none(), "{field} must not be sent");
    }
    assert_eq!(body["tools"].as_array().unwrap().len(), 3);

    // A model without server-side fallbacks gets neither the field nor the beta header.
    let server = fake_api(vec![final_text("No.")]).await;
    let config = self::config(&server, &[("RAG_MODEL", "claude-haiku-5-5")]);
    ask(&config, "Anything?").await.unwrap();
    let request = &server.received_requests().await.unwrap()[0];
    assert!(request.headers.get("anthropic-beta").is_none());
    let body: Value = serde_json::from_slice(&request.body).unwrap();
    assert!(body.get("fallbacks").is_none());
}

#[tokio::test]
async fn after_the_round_limit_the_model_must_answer() {
    let server = fake_api(vec![
        tool_use("t1", "search_docs", json!({"query": "feed"})),
        tool_use("t2", "search_docs", json!({"query": "broker"})),
        final_text("Feed or broker [stack/docs/EVENTS.md#transport@v1]."),
    ])
    .await;
    let config = config(&server, &[("RAG_MAX_ROUNDS", "2")]);
    let answer = ask(&config, "Transports?").await.unwrap();
    assert_eq!(answer.rounds, 2);
    assert!(!answer.refused);
    let bodies = bodies(&server).await;
    assert_eq!(bodies.len(), 3);
    assert_eq!(bodies[0]["tool_choice"]["type"], "auto");
    assert_eq!(bodies[1]["tool_choice"]["type"], "auto");
    assert_eq!(bodies[2]["tool_choice"]["type"], "none");
    let last_user = bodies[2]["messages"]
        .as_array()
        .unwrap()
        .last()
        .unwrap()
        .clone();
    let nudge = last_user["content"]
        .as_array()
        .unwrap()
        .last()
        .unwrap()
        .clone();
    assert_eq!(nudge["type"], "text");
    assert!(
        nudge["text"]
            .as_str()
            .unwrap()
            .contains("used all tool rounds")
    );
}

#[tokio::test]
async fn a_tool_call_after_the_limit_ends_the_loop_anyway() {
    let server = fake_api(vec![
        tool_use("t1", "search_docs", json!({"query": "feed"})),
        tool_use("t2", "search_docs", json!({"query": "again"})),
    ])
    .await;
    let config = config(&server, &[("RAG_MAX_ROUNDS", "1")]);
    let answer = ask(&config, "Transports?").await.unwrap();
    assert_eq!(bodies(&server).await.len(), 2);
    assert!(answer.refused);
    assert_eq!(answer.stop_reason, "tool_use");
}

#[tokio::test]
async fn citations_to_chunks_never_retrieved_are_dropped() {
    let server = fake_api(vec![
        tool_use("t1", "search_docs", json!({"query": "3-D Secure"})),
        final_text("Code 123456 [pay/README.md#test-cards@v1, pay/README.md#secrets@v1]. Also [stack/docs/EVENTS.md#refunds@v1]."),
    ])
    .await;
    let config = config(&server, &[]);
    let answer = ask(&config, "3-D Secure?").await.unwrap();
    assert_eq!(
        answer.answer,
        "Code 123456 [pay/README.md#test-cards@v1]. Also."
    );
    assert_eq!(
        answer.dropped_citations,
        [
            "pay/README.md#secrets@v1",
            "stack/docs/EVENTS.md#refunds@v1"
        ]
    );
    assert!(!answer.refused);
    assert!(answer.draft.unwrap().contains("#secrets@v1"));

    // With checking off the same citations stay, flagged.
    let server = fake_api(vec![
        tool_use("t1", "search_docs", json!({"query": "3-D Secure"})),
        final_text("Code 123456 [pay/README.md#secrets@v1]."),
    ])
    .await;
    let config = self::config(&server, &[("RAG_CITATION_CHECK", "off")]);
    let answer = ask(&config, "3-D Secure?").await.unwrap();
    assert_eq!(answer.answer, "Code 123456 [pay/README.md#secrets@v1].");
    assert!(!answer.citations[0].verified);
    assert!(!answer.refused);
}

#[tokio::test]
async fn an_answer_without_a_supported_citation_is_a_refusal() {
    let server = fake_api(vec![
        tool_use(
            "t1",
            "search_docs",
            json!({"query": "kubernetes helm", "repo": "stack"}),
        ),
        final_text("The documentation does not cover this question."),
    ])
    .await;
    let config = config(&server, &[]);
    let answer = ask(&config, "How do I deploy with Helm?").await.unwrap();
    assert!(answer.refused);
    assert_eq!(
        answer.answer,
        "The documentation does not cover this question. Searched: stack."
    );

    // An answer from general knowledge, citing nothing it retrieved, is refused too.
    let server = fake_api(vec![final_text(
        "Use helm install [stack/docs/HELM.md#install@v1].",
    )])
    .await;
    let config = self::config(&server, &[]);
    let answer = ask(&config, "How do I deploy with Helm?").await.unwrap();
    assert!(answer.refused);
    assert_eq!(answer.dropped_citations, ["stack/docs/HELM.md#install@v1"]);
}

#[tokio::test]
async fn a_refusal_that_points_elsewhere_keeps_its_text() {
    let server = fake_api(vec![
        tool_use("t1", "search_docs", json!({"query": "feed"})),
        final_text("The documentation does not cover this question.\n\nIt does describe the feed [stack/docs/EVENTS.md#transport@v1]."),
    ])
    .await;
    let config = config(&server, &[]);
    let answer = ask(&config, "Kubernetes?").await.unwrap();
    assert!(answer.refused);
    assert!(
        answer
            .answer
            .ends_with("[stack/docs/EVENTS.md#transport@v1].")
    );
}

#[tokio::test]
async fn a_model_refusal_is_reported_as_such() {
    let server = fake_api(vec![message("refusal", json!([]))]).await;
    let config = config(&server, &[]);
    let answer = ask(&config, "?").await.unwrap();
    assert!(answer.refused);
    assert_eq!(answer.stop_reason, "refusal");
    assert!(answer.answer.starts_with("The model declined to answer."));
}

#[tokio::test]
async fn malformed_tool_input_comes_back_as_a_tool_error() {
    let server = fake_api(vec![
        message(
            "tool_use",
            json!([
                {"type": "tool_use", "id": "a", "name": "search_docs", "input": {"limit": "many"}},
                {"type": "tool_use", "id": "b", "name": "search_docs", "input": {"query": "feed", "limit": 99}},
                {"type": "tool_use", "id": "c", "name": "delete_docs", "input": {}},
                {"type": "tool_use", "id": "d", "name": "read_document", "input": {"repo": "stack", "path": "nope.md"}}
            ]),
        ),
        final_text("The documentation does not cover this question."),
    ])
    .await;
    let config = config(&server, &[]);
    let answer = ask(&config, "?").await.unwrap();
    let errors: Vec<&str> = answer
        .tool_calls
        .iter()
        .map(|c| c.error.as_deref().unwrap())
        .collect();
    assert_eq!(errors[0], "`query` is required");
    assert_eq!(errors[1], "`limit` must be an integer from 1 to 20");
    assert!(errors[2].starts_with("unknown tool `delete_docs`"));
    assert!(errors[3].starts_with("no document stack/nope.md"));
    let bodies = bodies(&server).await;
    // All four results go back in one user message, each marked as an error.
    let results = bodies[1]["messages"][2]["content"]
        .as_array()
        .unwrap()
        .clone();
    assert_eq!(results.len(), 4);
    assert!(results.iter().all(|r| r["is_error"] == true));
    assert_eq!(results[0]["content"], "Error: `query` is required");
}

#[tokio::test]
async fn overload_mid_loop_is_retried() {
    let server = fake_api(vec![
        tool_use("t1", "search_docs", json!({"query": "feed"})),
        api_error(529, "overloaded_error"),
        api_error(429, "rate_limit_error").insert_header("retry-after", "0"),
        final_text("Feed [stack/docs/EVENTS.md#transport@v1]."),
    ])
    .await;
    let config = config(&server, &[]);
    let answer = ask(&config, "Transports?").await.unwrap();
    assert!(!answer.refused);
    assert_eq!(bodies(&server).await.len(), 4);
}

#[tokio::test]
async fn persistent_errors_mid_loop_stop_the_answer() {
    let server = fake_api(vec![
        tool_use("t1", "search_docs", json!({"query": "feed"})),
        api_error(529, "overloaded_error"),
        api_error(529, "overloaded_error"),
        api_error(529, "overloaded_error"),
    ])
    .await;
    let config = config(&server, &[]);
    let error = ask(&config, "Transports?").await.unwrap_err();
    assert!(
        matches!(
            error,
            agent::AgentError::Llm(LlmError::Exhausted {
                attempts: 3,
                status: 529,
                ..
            })
        ),
        "{error:?}"
    );

    let server = fake_api(vec![
        tool_use("t1", "search_docs", json!({"query": "feed"})),
        api_error(400, "invalid_request_error"),
    ])
    .await;
    let config = self::config(&server, &[]);
    let error = ask(&config, "Transports?").await.unwrap_err();
    assert_eq!(
        error.to_string(),
        "the Anthropic API refused the request (400 invalid_request_error): invalid_request_error from the fake"
    );
    assert_eq!(bodies(&server).await.len(), 2, "a 400 is not retried");
}

#[tokio::test]
async fn a_rejected_key_is_named_and_not_shown() {
    let server = fake_api(vec![api_error(401, "authentication_error")]).await;
    let config = config(&server, &[]);
    let error = ask(&config, "?").await.unwrap_err();
    let shown = error.to_string();
    assert_eq!(
        shown,
        "the Anthropic API rejected ANTHROPIC_API_KEY (401 authentication_error): check the key"
    );
    assert!(!shown.contains(KEY));
    assert_eq!(bodies(&server).await.len(), 1, "a 401 is not retried");
}

#[tokio::test]
async fn llm_mode_without_a_key_names_the_variable() {
    let config = Config::from_map(&std::collections::HashMap::new())
        .unwrap()
        .llm;
    let error = agent::ask::<AnthropicClient, _>(None, &FakeLibrary::new(), &config, "?")
        .await
        .unwrap_err();
    assert!(
        error
            .to_string()
            .starts_with("ANTHROPIC_API_KEY is not set"),
        "{error}"
    );
}

#[tokio::test]
async fn mock_mode_quotes_the_top_chunks_without_a_model() {
    let mut config = Config::from_map(&std::collections::HashMap::new())
        .unwrap()
        .llm;
    config.mode = Mode::Mock;
    let library = FakeLibrary::new();
    let answer = agent::ask::<AnthropicClient, _>(None, &library, &config, "refund over the feed")
        .await
        .unwrap();
    assert!(!answer.refused);
    assert_eq!(answer.mode, Mode::Mock);
    assert!(answer.answer.starts_with("Mock mode (no model)"));
    assert!(answer.answer.contains("[stack/docs/EVENTS.md#refunds@v1]"));
    assert!(answer.model.is_none());
    assert_eq!(answer.usage.input_tokens, 0);

    let answer = agent::ask::<AnthropicClient, _>(None, &library, &config, "capital of France")
        .await
        .unwrap();
    assert!(answer.refused);
    assert_eq!(
        answer.answer,
        "The documentation does not cover this question. Searched: pay, stack."
    );
}

#[tokio::test]
async fn full_context_sends_the_corpus_once_without_tools() {
    let server = fake_api(vec![final_text(
        "Code 123456 [pay/README.md#test-cards@v1].",
    )])
    .await;
    // Only the evaluation runs this strategy, so RAG_STRATEGY does not accept it.
    let mut config = config(&server, &[]);
    config.strategy = Strategy::FullContext;
    let answer = ask(&config, "3-D Secure code?").await.unwrap();
    assert!(!answer.refused);
    assert_eq!(answer.strategy, Strategy::FullContext);
    assert_eq!(answer.retrieved.len(), 3);
    let bodies = bodies(&server).await;
    assert_eq!(bodies.len(), 1);
    assert!(bodies[0].get("tools").is_none());
    let system = bodies[0]["system"][0]["text"].as_str().unwrap();
    assert!(system.contains("cite as [stack/docs/EVENTS.md#refunds@v1]"));
    assert!(!system.contains("search_docs"));
    assert_eq!(bodies[0]["system"][0]["cache_control"]["type"], "ephemeral");
}

#[tokio::test]
async fn single_shot_searches_once_and_sends_only_the_hits() {
    let server = fake_api(vec![final_text(
        "Use 4000 0000 0000 3220; the code is 123456 [pay/README.md#test-cards@v1].",
    )])
    .await;
    let config = config(&server, &[("RAG_STRATEGY", "single-shot")]);
    let answer = ask(&config, "What is the 3-D Secure code?").await.unwrap();
    assert!(!answer.refused);
    assert_eq!(answer.strategy, Strategy::SingleShot);
    assert_eq!(answer.rounds, 0);
    assert_eq!(answer.tool_calls, Vec::new());
    assert_eq!(answer.dropped_citations, Vec::<String>::new());
    assert!(answer.citations.iter().all(|c| c.verified));
    let retrieved: Vec<&str> = answer
        .retrieved
        .iter()
        .map(|r| r.citation.as_str())
        .collect();
    assert_eq!(
        retrieved,
        ["pay/README.md#test-cards@v1"],
        "only the search hits"
    );
    let bodies = bodies(&server).await;
    assert_eq!(bodies.len(), 1, "one request");
    assert!(bodies[0].get("tools").is_none());
    let system = bodies[0]["system"][0]["text"].as_str().unwrap();
    assert!(!system.contains("search_docs"));
    assert!(
        !system.contains("cite as"),
        "the chunks are in the user turn, not the system prompt"
    );
    let user = bodies[0]["messages"][0]["content"].as_str().unwrap();
    assert!(
        user.contains("cite as [pay/README.md#test-cards@v1]"),
        "{user}"
    );
    assert!(!user.contains("stack/docs/EVENTS.md"), "{user}");
    assert!(user.ends_with("Question: What is the 3-D Secure code?"));
}

#[tokio::test]
async fn single_shot_cites_nothing_it_was_not_given() {
    let server = fake_api(vec![final_text(
        "Refunds use the feed [stack/docs/EVENTS.md#refunds@v1].",
    )])
    .await;
    let config = config(&server, &[("RAG_STRATEGY", "single-shot")]);
    let answer = ask(&config, "What is the 3-D Secure code?").await.unwrap();
    assert_eq!(
        answer.dropped_citations,
        ["stack/docs/EVENTS.md#refunds@v1"]
    );
    assert!(answer.refused, "no verified citation left");
}
