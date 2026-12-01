//! Model providers. A provider takes a Messages API request body and returns the response
//! body; the agent builds the requests and reads the responses. Only Anthropic's Messages API
//! is implemented (there is no official Rust SDK; tool use and prompt caching are plain JSON).
//! Keyless answers do not go through a provider at all: see `agent::mock_answer`.

pub mod anthropic;
pub mod pricing;

use serde::Serialize;
use serde_json::Value;

#[derive(Debug, thiserror::Error)]
pub enum LlmError {
    #[error(
        "ANTHROPIC_API_KEY is not set: llm mode needs your own Anthropic API key (or use RAG_MODE=mock)"
    )]
    MissingKey,
    #[error("the Anthropic API rejected ANTHROPIC_API_KEY ({status} {kind}): check the key")]
    Rejected { status: u16, kind: String },
    #[error("the Anthropic API refused the request ({status} {kind}): {message}")]
    Request {
        status: u16,
        kind: String,
        message: String,
    },
    #[error(
        "the Anthropic API was still failing after {attempts} attempts ({status} {kind}): {message}"
    )]
    Exhausted {
        attempts: u32,
        status: u16,
        kind: String,
        message: String,
    },
    #[error("cannot reach the Anthropic API after {attempts} attempts: {message}")]
    Unreachable { attempts: u32, message: String },
    #[error("unexpected response from the Anthropic API: {0}")]
    Malformed(String),
}

/// Token usage of one response, or summed over a conversation.
#[derive(Debug, Clone, Copy, Default, Serialize, PartialEq, Eq)]
pub struct Usage {
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cache_creation_input_tokens: u64,
    pub cache_read_input_tokens: u64,
}

impl Usage {
    pub fn from_response(response: &Value) -> Self {
        let field = |name: &str| {
            response
                .pointer(&format!("/usage/{name}"))
                .and_then(Value::as_u64)
                .unwrap_or(0)
        };
        Self {
            input_tokens: field("input_tokens"),
            output_tokens: field("output_tokens"),
            cache_creation_input_tokens: field("cache_creation_input_tokens"),
            cache_read_input_tokens: field("cache_read_input_tokens"),
        }
    }

    pub fn add(&mut self, other: Self) {
        self.input_tokens += other.input_tokens;
        self.output_tokens += other.output_tokens;
        self.cache_creation_input_tokens += other.cache_creation_input_tokens;
        self.cache_read_input_tokens += other.cache_read_input_tokens;
    }
}

/// Something that answers Messages API requests.
pub trait Provider: Send + Sync {
    /// Sends one request body (`model`, `messages`, `tools`, ...) and returns the response body.
    fn messages(
        &self,
        body: &Value,
    ) -> impl std::future::Future<Output = Result<Value, LlmError>> + Send;
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn usage_is_read_and_summed() {
        let mut total = Usage::default();
        let response = json!({"usage": {"input_tokens": 10, "output_tokens": 5, "cache_read_input_tokens": 100}});
        total.add(Usage::from_response(&response));
        total.add(Usage::from_response(&response));
        assert_eq!(
            total,
            Usage {
                input_tokens: 20,
                output_tokens: 10,
                cache_creation_input_tokens: 0,
                cache_read_input_tokens: 200
            }
        );
    }

    #[test]
    fn error_messages_never_carry_the_key() {
        let error = LlmError::Rejected {
            status: 401,
            kind: "authentication_error".into(),
        };
        assert_eq!(
            error.to_string(),
            "the Anthropic API rejected ANTHROPIC_API_KEY (401 authentication_error): check the key"
        );
    }
}
