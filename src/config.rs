//! Runtime configuration from environment variables. `Config::from_map` takes any map so tests
//! never touch the process environment.

use std::collections::HashMap;
use std::fmt;
use std::path::PathBuf;

/// The knowledge base unless `RAG_KB` says otherwise (`/kb` in the image).
pub const DEFAULT_KB: &str = "kb";
/// The answering model unless `RAG_MODEL` says otherwise.
pub const DEFAULT_MODEL: &str = "claude-sonnet-5-5";
pub const DEFAULT_ANTHROPIC_URL: &str = "https://api.anthropic.com";
/// The most one answer may cost unless `RAG_MAX_BUDGET_USD` says otherwise.
pub const DEFAULT_MAX_BUDGET_USD: f64 = 1.0;

/// `llm`: Claude Code answers. `mock`: no model, the best matching lines quoted with citations.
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

/// Which credentials `claude -p` gets (`RAG_HARNESS_AUTH`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HarnessAuth {
    /// `CLAUDE_CODE_OAUTH_TOKEN` when set, else `ANTHROPIC_API_KEY`, else the CLI's login.
    Auto,
    /// `ANTHROPIC_API_KEY`, with `--bare`: the students' way.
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

/// The harness: the `claude` CLI and its credentials.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HarnessConfig {
    /// The `claude` executable (`RAG_HARNESS_CLAUDE`).
    pub command: String,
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
#[derive(Debug, Clone, PartialEq)]
pub struct LlmConfig {
    pub mode: Mode,
    pub model: String,
    /// `--effort` of the harness: low, medium, high, xhigh or max.
    pub effort: String,
    /// `--max-budget-usd` of the harness, per answer.
    pub max_budget_usd: f64,
    pub api_key: Option<Secret>,
    /// The Messages API, for the evaluation's judge.
    pub base_url: String,
    /// Retries of a judge request that failed with 429, 5xx, 529 or a connection error.
    pub max_retries: u32,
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

#[derive(Debug, Clone, PartialEq)]
pub struct Config {
    /// The knowledge base made by `docs-rag build` (`RAG_KB`).
    pub kb: PathBuf,
    pub llm: LlmConfig,
}

impl Config {
    pub fn from_env() -> Result<Self, ConfigError> {
        Self::from_map(&std::env::vars().collect())
    }

    pub fn from_map(env: &HashMap<String, String>) -> Result<Self, ConfigError> {
        let get = |name: &str| env.get(name).map(|v| v.trim()).filter(|v| !v.is_empty());
        let max_budget_usd = parse(
            get("RAG_MAX_BUDGET_USD"),
            "RAG_MAX_BUDGET_USD",
            "a positive number of dollars",
            DEFAULT_MAX_BUDGET_USD,
        )?;
        if max_budget_usd <= 0.0 || !max_budget_usd.is_finite() {
            return Err(ConfigError::Invalid {
                name: "RAG_MAX_BUDGET_USD",
                expected: "a positive number of dollars",
                value: max_budget_usd.to_string(),
            });
        }
        Ok(Self {
            kb: PathBuf::from(get("RAG_KB").unwrap_or(DEFAULT_KB)),
            llm: LlmConfig {
                mode: parse(get("RAG_MODE"), "RAG_MODE", "llm or mock", Mode::Llm)?,
                model: get("RAG_MODEL").unwrap_or(DEFAULT_MODEL).to_owned(),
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
                max_budget_usd,
                api_key: get("ANTHROPIC_API_KEY").map(Secret::new),
                base_url: get("ANTHROPIC_BASE_URL")
                    .unwrap_or(DEFAULT_ANTHROPIC_URL)
                    .trim_end_matches('/')
                    .to_owned(),
                max_retries: parse(get("RAG_MAX_RETRIES"), "RAG_MAX_RETRIES", "a number", 4)?,
                check_citations: parse_switch(
                    get("RAG_CITATION_CHECK"),
                    "RAG_CITATION_CHECK",
                    true,
                )?,
                harness: HarnessConfig {
                    command: get("RAG_HARNESS_CLAUDE").unwrap_or("claude").to_owned(),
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
    fn defaults() {
        let config = Config::from_map(&env(&[])).unwrap();
        assert_eq!(config.kb, PathBuf::from("kb"));
        let llm = config.llm;
        assert_eq!(llm.mode, Mode::Llm);
        assert_eq!(llm.model, "claude-sonnet-5-5");
        assert_eq!(llm.effort, "medium");
        assert!((llm.max_budget_usd - 1.0).abs() < f64::EPSILON);
        assert_eq!(llm.api_key, None);
        assert_eq!(llm.base_url, "https://api.anthropic.com");
        assert!(llm.check_citations);
        assert_eq!(llm.harness.command, "claude");
        assert_eq!(llm.harness.auth, HarnessAuth::Auto);
    }

    #[test]
    fn settings_are_read_and_checked() {
        let config = Config::from_map(&env(&[
            ("RAG_KB", "/kb"),
            ("RAG_MODE", "mock"),
            ("RAG_MODEL", "claude-haiku-5-5"),
            ("RAG_MAX_BUDGET_USD", "0.25"),
            ("ANTHROPIC_BASE_URL", "http://127.0.0.1:9/"),
            ("RAG_CITATION_CHECK", "off"),
            ("RAG_HARNESS_AUTH", "login"),
        ]))
        .unwrap();
        assert_eq!(config.kb, PathBuf::from("/kb"));
        assert_eq!(config.llm.mode, Mode::Mock);
        assert!((config.llm.max_budget_usd - 0.25).abs() < f64::EPSILON);
        assert_eq!(config.llm.base_url, "http://127.0.0.1:9");
        assert!(!config.llm.check_citations);
        assert_eq!(config.llm.harness.auth, HarnessAuth::Login);
        for (name, value) in [
            ("RAG_MODE", "fake"),
            ("RAG_EFFORT", "extreme"),
            ("RAG_MAX_BUDGET_USD", "-1"),
            ("RAG_MAX_BUDGET_USD", "lots"),
            ("RAG_CITATION_CHECK", "maybe"),
            ("RAG_HARNESS_AUTH", "password"),
        ] {
            let error = Config::from_map(&env(&[(name, value)])).unwrap_err();
            assert!(error.to_string().starts_with(name), "{error}");
        }
    }

    #[test]
    fn debug_never_shows_secrets() {
        let config = Config::from_map(&env(&[
            ("ANTHROPIC_API_KEY", "sk-ant-secret-value"),
            ("CLAUDE_CODE_OAUTH_TOKEN", "oauth-secret-value"),
        ]))
        .unwrap();
        let shown = format!("{config:?}");
        assert!(!shown.contains("secret-value"), "{shown}");
        assert!(shown.contains("Secret(***)"), "{shown}");
    }
}
