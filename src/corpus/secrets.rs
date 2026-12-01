//! The last line of defence of the allowlist: a chunk that looks like it carries a credential is
//! not indexed. Only high-confidence shapes are checked (private keys, cloud and API keys,
//! tokens with a known prefix); placeholder passwords in Compose files are not credentials.

use std::sync::LazyLock;

use regex::Regex;

static PATTERNS: LazyLock<Vec<(&'static str, Regex)>> = LazyLock::new(|| {
    [
        (
            "private key",
            r"-----BEGIN (?:RSA |EC |DSA |OPENSSH |ENCRYPTED )?PRIVATE KEY-----",
        ),
        ("AWS access key id", r"\b(?:AKIA|ASIA)[0-9A-Z]{16}\b"),
        ("Anthropic API key", r"\bsk-ant-[A-Za-z0-9_-]{20,}"),
        ("OpenAI API key", r"\bsk-(?:proj-)?[A-Za-z0-9]{32,}"),
        (
            "GitHub token",
            r"\b(?:ghp|gho|ghu|ghs|ghr|github_pat)_[A-Za-z0-9_]{30,}",
        ),
        ("Slack token", r"\bxox[abposr]-[A-Za-z0-9-]{10,}"),
        ("Google API key", r"\bAIza[0-9A-Za-z_-]{35}\b"),
        ("Docker Hub token", r"\bdckr_pat_[A-Za-z0-9_-]{20,}"),
        ("Vault token", r"\bhvs\.[A-Za-z0-9_-]{24,}"),
        ("Ansible vault", r"\$ANSIBLE_VAULT;"),
    ]
    .into_iter()
    .map(|(name, pattern)| (name, Regex::new(pattern).expect("valid pattern")))
    .collect()
});

/// The kind of credential the text seems to contain, if any.
pub fn credential_kind(text: &str) -> Option<&'static str> {
    PATTERNS
        .iter()
        .find(|(_, pattern)| pattern.is_match(text))
        .map(|(name, _)| *name)
}

#[cfg(test)]
mod tests {
    use super::credential_kind;

    #[test]
    fn known_credential_shapes_are_caught() {
        let anthropic = format!("export ANTHROPIC_API_KEY=sk-ant-{}", "a1".repeat(20));
        assert_eq!(credential_kind(&anthropic), Some("Anthropic API key"));
        assert_eq!(
            credential_kind("-----BEGIN OPENSSH PRIVATE KEY-----\nabc"),
            Some("private key")
        );
        assert_eq!(
            credential_kind("aws_access_key_id = AKIAIOSFODNN7EXAMPLE"),
            Some("AWS access key id")
        );
        let github = format!("token: ghp_{}", "A".repeat(36));
        assert_eq!(credential_kind(&github), Some("GitHub token"));
        assert_eq!(
            credential_kind("$ANSIBLE_VAULT;1.1;AES256\n3061"),
            Some("Ansible vault")
        );
    }

    #[test]
    fn placeholders_and_prose_are_not_credentials() {
        for text in [
            "POSTGRES_PASSWORD: postgres",
            "Set ANTHROPIC_API_KEY in a git-ignored .env file.",
            "The key starts with sk-ant- and is never logged.",
            "JWT_SECRET: ${JWT_SECRET:-change-me}",
            "-----BEGIN PUBLIC KEY-----",
        ] {
            assert_eq!(credential_kind(text), None, "{text}");
        }
    }
}
