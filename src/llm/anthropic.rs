//! The Anthropic Messages API over HTTP: `POST /v1/messages` with the key from the environment,
//! retries with backoff on 429, 5xx, 529 and connection errors (honouring `retry-after` and
//! `x-should-retry`), and clear errors for a missing or rejected key.

use std::time::Duration;

use serde_json::Value;

use super::{LlmError, Provider};
use crate::config::{LlmConfig, Secret};

/// The API version this client speaks.
pub const API_VERSION: &str = "2026-10-21";
/// The beta that enables `fallbacks: "default"` (server-side refusal fallbacks).
pub const FALLBACK_BETA: &str = "server-side-fallback-2026-07-01";
/// The longest wait between attempts, whatever `retry-after` says.
const MAX_BACKOFF: Duration = Duration::from_secs(30);

pub struct AnthropicClient {
    http: reqwest::Client,
    key: Secret,
    base_url: String,
    max_retries: u32,
    /// The first wait between attempts; doubles each time.
    initial_backoff: Duration,
}

impl std::fmt::Debug for AnthropicClient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AnthropicClient")
            .field("base_url", &self.base_url)
            .finish_non_exhaustive()
    }
}

impl AnthropicClient {
    /// A client for `config`, or [`LlmError::MissingKey`] when no key is set.
    pub fn new(config: &LlmConfig) -> Result<Self, LlmError> {
        let key = config.api_key.clone().ok_or(LlmError::MissingKey)?;
        // reqwest is built without a default crypto provider; ring is the one in use.
        #[expect(
            deprecated,
            reason = "ring stays the TLS provider; moving to aws-lc-rs (post-quantum key exchange) is a separate change"
        )]
        let _ = rustls::crypto::ring::default_provider().install_default();
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(300))
            .connect_timeout(Duration::from_secs(10))
            .user_agent(concat!("docs-rag/", env!("CARGO_PKG_VERSION")))
            .build()
            .map_err(|e| LlmError::Malformed(format!("cannot build the HTTP client: {e}")))?;
        Ok(Self {
            http,
            key,
            base_url: config.base_url.clone(),
            max_retries: config.max_retries,
            initial_backoff: Duration::from_secs(1),
        })
    }

    /// Shorter waits, for tests.
    #[must_use]
    pub fn with_initial_backoff(mut self, backoff: Duration) -> Self {
        self.initial_backoff = backoff;
        self
    }

    fn backoff(&self, attempt: u32, retry_after: Option<Duration>) -> Duration {
        let exponential = self
            .initial_backoff
            .saturating_mul(2u32.saturating_pow(attempt.saturating_sub(1)));
        retry_after.unwrap_or(exponential).min(MAX_BACKOFF)
    }

    async fn send_once(&self, body: &Value) -> Result<reqwest::Response, reqwest::Error> {
        let mut request = self
            .http
            .post(format!("{}/v1/messages", self.base_url))
            .header("x-api-key", self.key.expose())
            .header("anthropic-version", API_VERSION)
            .json(body);
        // The fallback beta goes with a body that asks for fallbacks, and only then.
        if body.get("fallbacks").is_some() {
            request = request.header("anthropic-beta", FALLBACK_BETA);
        }
        request.send().await
    }
}

/// `{"type":"error","error":{"type":"overloaded_error","message":"..."}}`, leniently.
fn error_details(body: &str) -> (String, String) {
    let parsed: Option<Value> = serde_json::from_str(body).ok();
    let kind = parsed
        .as_ref()
        .and_then(|v| v.pointer("/error/type"))
        .and_then(Value::as_str)
        .unwrap_or("unknown_error")
        .to_owned();
    let message = parsed
        .as_ref()
        .and_then(|v| v.pointer("/error/message"))
        .and_then(Value::as_str)
        .map_or_else(|| body.chars().take(300).collect(), str::to_owned);
    (kind, message)
}

fn retryable(status: u16) -> bool {
    matches!(status, 408 | 409 | 429 | 500..=599)
}

impl Provider for AnthropicClient {
    async fn messages(&self, body: &Value) -> Result<Value, LlmError> {
        let attempts = self.max_retries + 1;
        let mut attempt = 0;
        loop {
            attempt += 1;
            let response = match self.send_once(body).await {
                Ok(response) => response,
                Err(error) => {
                    if attempt >= attempts {
                        return Err(LlmError::Unreachable {
                            attempts,
                            message: error.without_url().to_string(),
                        });
                    }
                    let wait = self.backoff(attempt, None);
                    tracing::warn!("Anthropic API unreachable ({error}); retrying in {wait:?}");
                    tokio::time::sleep(wait).await;
                    continue;
                }
            };
            let status = response.status().as_u16();
            if response.status().is_success() {
                return response
                    .json::<Value>()
                    .await
                    .map_err(|e| LlmError::Malformed(e.without_url().to_string()));
            }
            let headers = response.headers().clone();
            let text = response.text().await.unwrap_or_default();
            let (kind, message) = error_details(&text);
            if matches!(status, 401 | 403) {
                return Err(LlmError::Rejected { status, kind });
            }
            let should_retry = headers
                .get("x-should-retry")
                .and_then(|v| v.to_str().ok())
                .map_or_else(|| retryable(status), |v| v == "true");
            if !should_retry {
                return Err(LlmError::Request {
                    status,
                    kind,
                    message,
                });
            }
            if attempt >= attempts {
                return Err(LlmError::Exhausted {
                    attempts,
                    status,
                    kind,
                    message,
                });
            }
            let retry_after = headers
                .get("retry-after")
                .and_then(|v| v.to_str().ok())
                .and_then(|v| v.trim().parse::<f64>().ok())
                .filter(|s| s.is_finite() && *s >= 0.0)
                .map(Duration::from_secs_f64);
            let wait = self.backoff(attempt, retry_after);
            tracing::warn!("Anthropic API answered {status} {kind}; retrying in {wait:?}");
            tokio::time::sleep(wait).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn error_bodies_are_read_leniently() {
        let (kind, message) = error_details(
            r#"{"type":"error","error":{"type":"overloaded_error","message":"Overloaded"}}"#,
        );
        assert_eq!(
            (kind.as_str(), message.as_str()),
            ("overloaded_error", "Overloaded")
        );
        let (kind, message) = error_details("<html>bad gateway</html>");
        assert_eq!(kind, "unknown_error");
        assert_eq!(message, "<html>bad gateway</html>");
    }

    #[test]
    fn backoff_doubles_and_honours_retry_after_up_to_a_cap() {
        let config = crate::config::Config::from_map(
            &[("ANTHROPIC_API_KEY".to_owned(), "k".to_owned())].into(),
        )
        .unwrap();
        let client = AnthropicClient::new(&config.llm).unwrap();
        assert_eq!(client.backoff(1, None), Duration::from_secs(1));
        assert_eq!(client.backoff(3, None), Duration::from_secs(4));
        assert_eq!(client.backoff(30, None), MAX_BACKOFF);
        assert_eq!(
            client.backoff(1, Some(Duration::from_secs(7))),
            Duration::from_secs(7)
        );
        assert_eq!(
            client.backoff(1, Some(Duration::from_secs(600))),
            MAX_BACKOFF
        );
    }

    #[test]
    fn a_missing_key_is_named() {
        let config = crate::config::Config::from_map(&std::collections::HashMap::new()).unwrap();
        let error = AnthropicClient::new(&config.llm).unwrap_err();
        assert!(error.to_string().contains("ANTHROPIC_API_KEY is not set"));
    }

    #[test]
    fn retryable_statuses() {
        for status in [429, 500, 502, 503, 529, 408] {
            assert!(retryable(status), "{status}");
        }
        for status in [400, 404, 413, 422] {
            assert!(!retryable(status), "{status}");
        }
    }
}
