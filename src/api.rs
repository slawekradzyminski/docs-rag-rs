//! The HTTP API, on a local port only:
//!
//! - `POST /ask` `{"question": "...", "mode"?: "llm"|"mock", "strategy"?: "agentic"|"single-shot"}`
//!   answers with citations, the retrieved chunks, tool calls, token usage and a trace id.
//! - `GET /search?q=...&repo=...&k=...` ranked chunks, no model.
//! - `GET /sources` the indexed repositories and their versions.
//! - `GET /health` 200 when the database answers.
//!
//! Errors are `{"error": "..."}` with 400 (bad input), 503 (no key, empty index, database
//! down) or 502 (the Anthropic API failed).

use std::sync::Arc;

use axum::extract::{Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::json;
use sqlx::PgPool;

use crate::agent::{self, AgentError, PgLibrary};
use crate::config::{LlmConfig, Mode, Strategy};
use crate::index;
use crate::llm::anthropic::AnthropicClient;

/// Most chunks one `GET /search` returns.
pub const MAX_K: usize = 50;
/// Longest question `POST /ask` takes, in characters.
pub const MAX_QUESTION: usize = 4_000;

#[derive(Clone)]
pub struct AppState {
    pub pool: PgPool,
    pub llm: Arc<LlmConfig>,
    /// The Anthropic client, when a key is configured.
    pub provider: Option<Arc<AnthropicClient>>,
}

impl AppState {
    /// State for `config`; the client is built only when a key is set.
    pub fn new(pool: PgPool, llm: LlmConfig) -> Self {
        let provider = AnthropicClient::new(&llm).ok().map(Arc::new);
        Self {
            pool,
            llm: Arc::new(llm),
            provider,
        }
    }
}

pub fn router(state: AppState) -> Router {
    Router::new()
        .route("/health", get(health))
        .route("/search", get(search))
        .route("/sources", get(sources))
        .route("/ask", post(ask))
        .layer(tower_http::catch_panic::CatchPanicLayer::new())
        .with_state(state)
}

fn error(status: StatusCode, message: impl Into<String>) -> Response {
    (status, Json(json!({"error": message.into()}))).into_response()
}

/// 200 with `{"status":"UP"}` when the database answers, 503 otherwise.
async fn health(State(state): State<AppState>) -> impl IntoResponse {
    let probe = sqlx::query_scalar::<_, i32>("SELECT 1").fetch_one(&state.pool);
    match tokio::time::timeout(std::time::Duration::from_secs(2), probe)
        .await
        .map_err(|_| "timed out".to_owned())
        .and_then(|result| result.map_err(|e| e.to_string()))
    {
        Ok(_) => (StatusCode::OK, Json(json!({"status": "UP"}))),
        Err(error) => {
            tracing::warn!("Health check: database unavailable: {error}");
            (
                StatusCode::SERVICE_UNAVAILABLE,
                Json(json!({"status": "DOWN", "database": "unavailable"})),
            )
        }
    }
}

#[derive(Deserialize)]
struct SearchQuery {
    q: Option<String>,
    repo: Option<String>,
    k: Option<usize>,
}

async fn search(State(state): State<AppState>, Query(query): Query<SearchQuery>) -> Response {
    let Some(q) = query.q.as_deref().map(str::trim).filter(|q| !q.is_empty()) else {
        return error(StatusCode::BAD_REQUEST, "the query parameter q is required");
    };
    let k = query.k.unwrap_or(state.llm.top_k);
    if !(1..=MAX_K).contains(&k) {
        return error(
            StatusCode::BAD_REQUEST,
            format!("k must be from 1 to {MAX_K}"),
        );
    }
    let repo = query.repo.as_deref().filter(|r| !r.is_empty());
    match index::search(&state.pool, q, repo, k).await {
        Ok(hits) => Json(json!({"query": q, "repo": repo, "hits": hits})).into_response(),
        Err(e) => error(
            StatusCode::SERVICE_UNAVAILABLE,
            format!("search failed: {e}"),
        ),
    }
}

async fn sources(State(state): State<AppState>) -> Response {
    match index::sources(&state.pool).await {
        Ok(sources) => Json(json!({"sources": sources})).into_response(),
        Err(e) => error(
            StatusCode::SERVICE_UNAVAILABLE,
            format!("cannot list sources: {e}"),
        ),
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AskRequest {
    question: String,
    #[serde(default)]
    mode: Option<String>,
    #[serde(default)]
    strategy: Option<String>,
}

async fn ask(
    State(state): State<AppState>,
    body: Result<Json<AskRequest>, axum::extract::rejection::JsonRejection>,
) -> Response {
    let Json(request) = match body {
        Ok(body) => body,
        Err(rejection) => return error(StatusCode::BAD_REQUEST, rejection.body_text()),
    };
    let question = request.question.trim();
    if question.is_empty() {
        return error(StatusCode::BAD_REQUEST, "question must not be empty");
    }
    if question.chars().count() > MAX_QUESTION {
        return error(
            StatusCode::BAD_REQUEST,
            format!("question is longer than {MAX_QUESTION} characters"),
        );
    }
    let mut config = (*state.llm).clone();
    if let Some(mode) = request.mode.as_deref() {
        let Ok(mode) = mode.parse::<Mode>() else {
            return error(StatusCode::BAD_REQUEST, "mode must be llm or mock");
        };
        config.mode = mode;
    }
    if let Some(strategy) = request.strategy.as_deref() {
        let Some(strategy) = Strategy::parse_runtime(strategy) else {
            return error(
                StatusCode::BAD_REQUEST,
                format!("strategy must be {}", Strategy::RUNTIME),
            );
        };
        config.strategy = strategy;
    }
    let library = PgLibrary(state.pool.clone());
    match agent::ask(state.provider.as_deref(), &library, &config, question).await {
        Ok(answer) => Json(answer).into_response(),
        Err(AgentError::Llm(crate::llm::LlmError::MissingKey)) => error(
            StatusCode::SERVICE_UNAVAILABLE,
            crate::llm::LlmError::MissingKey.to_string(),
        ),
        Err(e @ AgentError::Llm(_)) => error(StatusCode::BAD_GATEWAY, e.to_string()),
        Err(e @ (AgentError::EmptyIndex | AgentError::Library(_))) => {
            error(StatusCode::SERVICE_UNAVAILABLE, e.to_string())
        }
    }
}
