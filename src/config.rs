//! Runtime configuration from environment variables. `Config::from_map` takes any map so tests
//! never touch the process environment.

use std::collections::HashMap;
use std::fmt;

/// The default database: the `docs_rag` database and role on the stack's PostgreSQL (ADR 4).
pub const DEFAULT_DATABASE_URL: &str = "postgres://docs_rag:docs_rag@localhost:5432/docs_rag";
/// Local port of the HTTP API (`127.0.0.1:8095` in the Compose overlay).
pub const DEFAULT_PORT: u16 = 8095;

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
}

impl fmt::Debug for Config {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Config")
            .field("database_url", &redact_url(&self.database_url))
            .field("port", &self.port)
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
        })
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
