//! `GET /health` against a real PostgreSQL, and the healthcheck probe against a live listener.

mod common;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use docs_rag_rs::api::{AppState, router};

fn state(pool: sqlx::PgPool) -> AppState {
    let config = docs_rag_rs::config::Config::from_map(&std::collections::HashMap::new()).unwrap();
    AppState::new(pool, config.llm)
}
use http_body_util::BodyExt;
use tower::ServiceExt;

#[tokio::test]
async fn health_is_up_when_the_database_answers() {
    let Some(pool) = common::migrated_pool().await else {
        return;
    };
    let response = router(state(pool))
        .oneshot(Request::get("/health").body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let body = response.into_body().collect().await.unwrap().to_bytes();
    assert_eq!(&body[..], br#"{"status":"UP"}"#);
}

#[tokio::test]
async fn health_is_down_without_a_database() {
    // A lazy pool to a closed port: no connection is ever made.
    let pool = docs_rag_rs::db::pool("postgres://nobody:nothing@127.0.0.1:1/none").unwrap();
    let response = router(state(pool))
        .oneshot(Request::get("/health").body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
}

#[tokio::test]
async fn the_probe_reports_a_live_server_and_a_dead_port() {
    let Some(pool) = common::migrated_pool().await else {
        return;
    };
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        axum::serve(listener, router(state(pool))).await.unwrap();
    });
    let probe = tokio::task::spawn_blocking(move || docs_rag_rs::health::probe(port));
    assert!(probe.await.unwrap());
    let closed = tokio::task::spawn_blocking(|| docs_rag_rs::health::probe(1));
    assert!(!closed.await.unwrap());
}
