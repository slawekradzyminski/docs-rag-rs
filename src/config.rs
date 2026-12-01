//! Runtime configuration from environment variables. `Config::from_map` takes any map so tests
//! never touch the process environment.

use std::collections::HashMap;
use std::fmt;

/// The default database: the `docs_rag` database and role on the stack's PostgreSQL (ADR 4).
pub const DEFAULT_DATABASE_URL: &str = "postgres://docs_rag:docs_rag@localhost:5432/docs_rag";
/// Local port of the HTTP API (`127.0.0.1:8095` in the Compose overlay).
pub const DEFAULT_PORT: u16 = 8095;
/// The answering model unless `RAG_MODEL` says otherwise.
pub const DEFAULT_MODEL: &str = "claude-sonnet-5-5";
pub const DEFAULT_ANTHROPIC_URL: &str = "https://api.anthropic.com";

/// `llm`: answers from Claude. `mock`: no model, the top chunks quoted with citations.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Mode {
    Llm,
    Mock,
}

impl std::str::FromStr for Mode {
    type Err = ();
    fn from_str(value: &str) -> Result<Self, ()> {
        match value {
            "llm" => Ok(Self::Llm),
            "mock" => Ok(Self::Mock),
            _ => Err(()),
        }
    }
}

/// How a question is answered:
/// - `agentic`: the model searches with tools, as often as it needs, then answers.
/// - `single-shot`: one search with the question, the best chunks in one request, no tools.
/// - `full-context`: the whole corpus in one cached prompt. A baseline for `docs-rag eval` only:
///   the corpus is about 780K tokens, so the first question costs about $2.
/// - `harness`: Claude Code (`claude -p`) answers with file tools over the raw documents. For
///   `docs-rag eval` only, for now: the image has no `claude` CLI.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Strategy {
    Agentic,
    SingleShot,
    FullContext,
    Harness,
}

impl Strategy {
    pub const ALL: [Self; 4] = [
        Self::Agentic,
        Self::SingleShot,
        Self::Harness,
        Self::FullContext,
    ];
    /// What the answering interfaces (CLI `ask`, HTTP, MCP, `RAG_STRATEGY`) accept.
    pub const RUNTIME: &'static str = "agentic or single-shot";

    pub fn name(self) -> &'static str {
        match self {
            Self::Agentic => "agentic",
            Self::SingleShot => "single-shot",
            Self::FullContext => "full-context",
            Self::Harness => "harness",
        }
    }

    /// Parses a strategy the answering interfaces accept: not `full-context` or `harness`,
    /// which only the evaluation runs.
    pub fn parse_runtime(value: &str) -> Option<Self> {
        match value.parse() {
            Ok(Self::FullContext | Self::Harness) | Err(()) => None,
            Ok(strategy) => Some(strategy),
        }
    }
}

impl std::str::FromStr for Strategy {
    type Err = ();
    fn from_str(value: &str) -> Result<Self, ()> {
        Self::ALL.into_iter().find(|s| s.name() == value).ok_or(())
    }
}

/// [`Strategy`] as `RAG_STRATEGY` reads it: no `full-context`.
struct RuntimeStrategy(Strategy);

impl std::str::FromStr for RuntimeStrategy {
    type Err = ();
    fn from_str(value: &str) -> Result<Self, ()> {
        Strategy::parse_runtime(value).map(Self).ok_or(())
    }
}

/// Which credentials the `harness` strategy hands to `claude -p` (`RAG_HARNESS_AUTH`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HarnessAuth {
    /// `CLAUDE_CODE_OAUTH_TOKEN` when set, else `ANTHROPIC_API_KEY`, else the CLI's login.
    Auto,
    /// `ANTHROPIC_API_KEY`, with `--bare`.
    ApiKey,
    /// `CLAUDE_CODE_OAUTH_TOKEN`, a subscription token from `claude setup-token`.
    OauthToken,
    /// Whatever the `claude` CLI on this machine is logged in with.
    Login,
}

impl std::str::FromStr for HarnessAuth {
    type Err = ();
    fn from_str(value: &str) -> Result<Self, ()> {
        match value {
            "auto" => Ok(Self::Auto),
            "api-key" => Ok(Self::ApiKey),
            "oauth-token" => Ok(Self::OauthToken),
            "login" => Ok(Self::Login),
            _ => Err(()),
        }
    }
}

/// The `harness` strategy's settings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HarnessConfig {
    /// The `claude` executable (`RAG_HARNESS_CLAUDE`).
    pub command: String,
    /// The documents to answer from (`RAG_HARNESS_WORKSPACE`, made by `docs-rag workspace`).
    pub workspace: Option<std::path::PathBuf>,
    pub auth: HarnessAuth,
    /// `CLAUDE_CODE_OAUTH_TOKEN`.
    pub oauth_token: Option<Secret>,
}

/// A secret that never shows in `Debug` or logs.
#[derive(Clone, PartialEq, Eq)]
pub struct Secret(String);

impl Secret {
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Secret(***)")
    }
}

/// Settings of the answering side.
#[derive(Debug, Clone)]
pub struct LlmConfig {
    pub mode: Mode,
    pub strategy: Strategy,
    pub model: String,
    pub api_key: Option<Secret>,
    pub base_url: String,
    /// `output_config.effort`: low, medium, high, xhigh or max.
    pub effort: String,
    pub max_tokens: u32,
    /// Tool rounds before the model must answer.
    pub max_rounds: u32,
    /// Chunks a `search_docs` call returns unless the model asks for another number.
    pub top_k: usize,
    /// Retries of a request that failed with 429, 5xx, 529 or a connection error.
    pub max_retries: u32,
    /// Server-side refusal fallbacks (`fallbacks: "default"`).
    pub fallbacks: bool,
    /// Citation checking: unverified citations are dropped from the answer.
    pub check_citations: bool,
    pub harness: HarnessConfig,
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum ConfigError {
    #[error("{name} must be {expected}, got {value:?}")]
    Invalid {
        name: &'static str,
        expected: &'static str,
        value: String,
    },
}

#[derive(Clone)]
pub struct Config {
    pub database_url: String,
    pub port: u16,
    /// `RAG_SNAPSHOT`: an index file loaded into the database before the index is read.
    pub snapshot: Option<std::path::PathBuf>,
    pub llm: LlmConfig,
}

impl fmt::Debug for Config {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Config")
            .field("database_url", &redact_url(&self.database_url))
            .field("port", &self.port)
            .field("snapshot", &self.snapshot)
            .field("llm", &self.llm)
            .finish()
    }
}

impl Config {
    pub fn from_env() -> Result<Self, ConfigError> {
        Self::from_map(&std::env::vars().collect())
    }

    pub fn from_map(env: &HashMap<String, String>) -> Result<Self, ConfigError> {
        let get = |name: &str| env.get(name).map(|v| v.trim()).filter(|v| !v.is_empty());
        Ok(Self {
            database_url: get("DATABASE_URL")
                .unwrap_or(DEFAULT_DATABASE_URL)
                .to_owned(),
            port: parse(get("RAG_PORT"), "RAG_PORT", "a port number", DEFAULT_PORT)?,
            snapshot: get("RAG_SNAPSHOT").map(std::path::PathBuf::from),
            llm: LlmConfig {
                mode: parse(get("RAG_MODE"), "RAG_MODE", "llm or mock", Mode::Llm)?,
                strategy: parse(
                    get("RAG_STRATEGY"),
                    "RAG_STRATEGY",
                    Strategy::RUNTIME,
                    RuntimeStrategy(Strategy::Agentic),
                )?
                .0,
                model: get("RAG_MODEL").unwrap_or(DEFAULT_MODEL).to_owned(),
                api_key: get("ANTHROPIC_API_KEY").map(Secret::new),
                base_url: get("ANTHROPIC_BASE_URL")
                    .unwrap_or(DEFAULT_ANTHROPIC_URL)
                    .trim_end_matches('/')
                    .to_owned(),
                effort: match get("RAG_EFFORT").unwrap_or("medium") {
                    effort @ ("low" | "medium" | "high" | "xhigh" | "max") => effort.to_owned(),
                    other => {
                        return Err(ConfigError::Invalid {
                            name: "RAG_EFFORT",
                            expected: "low, medium, high, xhigh or max",
                            value: other.to_owned(),
                        });
                    }
                },
                max_tokens: parse(get("RAG_MAX_TOKENS"), "RAG_MAX_TOKENS", "a number", 16_000)?,
                max_rounds: parse(get("RAG_MAX_ROUNDS"), "RAG_MAX_ROUNDS", "a number", 6)?,
                top_k: parse(get("RAG_TOP_K"), "RAG_TOP_K", "a number", 8)?,
                max_retries: parse(get("RAG_MAX_RETRIES"), "RAG_MAX_RETRIES", "a number", 4)?,
                fallbacks: parse_switch(get("RAG_FALLBACKS"), "RAG_FALLBACKS", true)?,
                check_citations: parse_switch(
                    get("RAG_CITATION_CHECK"),
                    "RAG_CITATION_CHECK",
                    true,
                )?,
                harness: HarnessConfig {
                    command: get("RAG_HARNESS_CLAUDE").unwrap_or("claude").to_owned(),
                    workspace: get("RAG_HARNESS_WORKSPACE").map(std::path::PathBuf::from),
                    auth: parse(
                        get("RAG_HARNESS_AUTH"),
                        "RAG_HARNESS_AUTH",
                        "auto, api-key, oauth-token or login",
                        HarnessAuth::Auto,
                    )?,
                    oauth_token: get("CLAUDE_CODE_OAUTH_TOKEN").map(Secret::new),
                },
            },
        })
    }
}

fn parse_switch(
    value: Option<&str>,
    name: &'static str,
    default: bool,
) -> Result<bool, ConfigError> {
    match value {
        None => Ok(default),
        Some("on" | "true" | "1") => Ok(true),
        Some("off" | "false" | "0") => Ok(false),
        Some(other) => Err(ConfigError::Invalid {
            name,
            expected: "on or off",
            value: other.to_owned(),
        }),
    }
}

fn parse<T: std::str::FromStr>(
    value: Option<&str>,
    name: &'static str,
    expected: &'static str,
    default: T,
) -> Result<T, ConfigError> {
    match value {
        None => Ok(default),
        Some(value) => value.parse().map_err(|_| ConfigError::Invalid {
            name,
            expected,
            value: value.to_owned(),
        }),
    }
}

/// `postgres://user:secret@host/db` with the password replaced, for logs and `Debug`.
pub fn redact_url(url: &str) -> String {
    let Some((scheme, rest)) = url.split_once("://") else {
        return url.to_owned();
    };
    let Some((credentials, location)) = rest.rsplit_once('@') else {
        return url.to_owned();
    };
    match credentials.split_once(':') {
        Some((user, _)) => format!("{scheme}://{user}:***@{location}"),
        None => url.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env(pairs: &[(&str, &str)]) -> HashMap<String, String> {
        pairs
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect()
    }

    #[test]
    fn defaults_point_at_the_local_stack() {
        let config = Config::from_map(&env(&[])).unwrap();
        assert_eq!(config.database_url, DEFAULT_DATABASE_URL);
        assert_eq!(config.port, 8095);
    }

    #[test]
    fn a_bad_port_names_the_variable() {
        let error = Config::from_map(&env(&[("RAG_PORT", "eighty")])).unwrap_err();
        assert_eq!(
            error.to_string(),
            "RAG_PORT must be a port number, got \"eighty\""
        );
    }

    #[test]
    fn answering_defaults() {
        let llm = Config::from_map(&env(&[])).unwrap().llm;
        assert_eq!(llm.mode, Mode::Llm);
        assert_eq!(llm.strategy, Strategy::Agentic);
        assert_eq!(llm.model, "claude-sonnet-5-5");
        assert_eq!(llm.api_key, None);
        assert_eq!(llm.base_url, "https://api.anthropic.com");
        assert_eq!(llm.max_rounds, 6);
        assert!(llm.fallbacks && llm.check_citations);
    }

    #[test]
    fn answering_settings_are_read_and_checked() {
        let llm = Config::from_map(&env(&[
            ("RAG_MODE", "mock"),
            ("RAG_STRATEGY", "single-shot"),
            ("RAG_MODEL", "claude-haiku-5-5"),
            ("ANTHROPIC_BASE_URL", "http://127.0.0.1:9/"),
            ("RAG_CITATION_CHECK", "off"),
            ("RAG_TOP_K", "3"),
        ]))
        .unwrap()
        .llm;
        assert_eq!(llm.mode, Mode::Mock);
        assert_eq!(llm.strategy, Strategy::SingleShot);
        assert_eq!(llm.base_url, "http://127.0.0.1:9");
        assert!(!llm.check_citations);
        assert_eq!(llm.top_k, 3);
        for (name, value) in [
            ("RAG_MODE", "fake"),
            ("RAG_EFFORT", "extreme"),
            ("RAG_FALLBACKS", "maybe"),
            ("RAG_STRATEGY", "full-context"),
            ("RAG_STRATEGY", "harness"),
            ("RAG_HARNESS_AUTH", "password"),
        ] {
            let error = Config::from_map(&env(&[(name, value)])).unwrap_err();
            assert!(error.to_string().starts_with(name), "{error}");
        }
    }

    #[test]
    fn debug_never_shows_the_api_key() {
        let config =
            Config::from_map(&env(&[("ANTHROPIC_API_KEY", "sk-ant-secret-value")])).unwrap();
        let shown = format!("{config:?}");
        assert!(!shown.contains("secret-value"), "{shown}");
        assert!(shown.contains("Secret(***)"), "{shown}");
    }

    #[test]
    fn debug_hides_the_database_password() {
        let config = Config::from_map(&env(&[(
            "DATABASE_URL",
            "postgres://rag:hunter2@db:5432/docs_rag",
        )]))
        .unwrap();
        let shown = format!("{config:?}");
        assert!(!shown.contains("hunter2"), "{shown}");
        assert!(
            shown.contains("postgres://rag:***@db:5432/docs_rag"),
            "{shown}"
        );
    }
}
