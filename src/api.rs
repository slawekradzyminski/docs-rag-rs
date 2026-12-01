//! The HTTP API. Phase 0 serves only `GET /health`.

use axum::Router;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::routing::get;
use serde_json::json;
use sqlx::PgPool;

#[derive(Clone)]
pub struct AppState {
    pub pool: PgPool,
}

pub fn router(state: AppState) -> Router {
    Router::new()
        .route("/health", get(health))
        .layer(tower_http::catch_panic::CatchPanicLayer::new())
        .with_state(state)
}

/// 200 with `{"status":"UP"}` when the database answers, 503 otherwise.
async fn health(State(state): State<AppState>) -> impl IntoResponse {
    let probe = sqlx::query_scalar::<_, i32>("SELECT 1").fetch_one(&state.pool);
    match tokio::time::timeout(std::time::Duration::from_secs(2), probe)
        .await
        .map_err(|_| "timed out".to_owned())
        .and_then(|result| result.map_err(|e| e.to_string()))
    {
        Ok(_) => (StatusCode::OK, axum::Json(json!({"status": "UP"}))),
        Err(error) => {
            tracing::warn!("Health check: database unavailable: {error}");
            (
                StatusCode::SERVICE_UNAVAILABLE,
                axum::Json(json!({"status": "DOWN", "database": "unavailable"})),
            )
        }
    }
}
