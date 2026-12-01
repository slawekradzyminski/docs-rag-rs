//! The harness strategy against a fake `claude` executable: a shell script that prints a
//! stream of Claude Code events. Checks the command line, the cleared environment, the
//! credentials, citation checking against the files touched, and the reported cost.

#![cfg(unix)]

use std::collections::HashMap;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};

use docs_rag_rs::agent::{self, Library};
use docs_rag_rs::config::{Config, LlmConfig, Strategy};
use docs_rag_rs::index::{Hit, SourceInfo};

struct Docs;

#[expect(
    clippy::unused_async_trait_impl,
    reason = "the trait is async; the fake answers at once"
)]
impl Library for Docs {
    async fn search(&self, _: &str, _: Option<&str>, _: usize) -> Result<Vec<Hit>, String> {
        Ok(Vec::new())
    }

    async fn read_document(&self, _: &str, _: &str, _: Option<&str>) -> Result<Vec<Hit>, String> {
        Ok(Vec::new())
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

    async fn documents(&self, _: &str) -> Result<Vec<(String, String)>, String> {
        Ok(Vec::new())
    }

    async fn all_chunks(&self) -> Result<Vec<Hit>, String> {
        Ok(Vec::new())
    }
}

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "docs-rag-harness-{name}-{}",
        uuid::Uuid::new_v4().simple()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// A fake `claude` that records its arguments and environment, then answers `answer`.
fn fake_claude(dir: &Path, answer: &str) -> PathBuf {
    let script = dir.join("claude");
    let result = serde_json::json!({
        "type": "result", "subtype": "success", "is_error": false, "result": answer,
        "num_turns": 3, "total_cost_usd": 0.042,
        "usage": {"input_tokens": 5, "output_tokens": 50, "cache_read_input_tokens": 1000, "cache_creation_input_tokens": 200}
    });
    let body = format!(
        r#"#!/bin/sh
printf '%s\n' "$@" > "{dir}/args"
env > "{dir}/env"
cat > "{dir}/stdin"
echo '{{"type":"system","subtype":"init"}}'
echo '{{"type":"assistant","message":{{"model":"claude-sonnet-5-5","content":[{{"type":"tool_use","id":"a","name":"Grep","input":{{"pattern":"3-D Secure"}}}}]}}}}'
echo '{{"type":"user","message":{{"content":[{{"type":"tool_result","tool_use_id":"a","content":"pay/README.md:3: 3-D Secure"}}]}}}}'
echo '{result}'
"#,
        dir = dir.display(),
    );
    std::fs::write(&script, body).unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    script
}

fn config(dir: &Path, script: &Path, extra: &[(&str, &str)]) -> LlmConfig {
    let mut env: HashMap<String, String> = extra
        .iter()
        .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
        .collect();
    env.insert("RAG_HARNESS_CLAUDE".into(), script.display().to_string());
    env.insert("RAG_HARNESS_WORKSPACE".into(), dir.display().to_string());
    let mut config = Config::from_map(&env).unwrap().llm;
    config.strategy = Strategy::Harness;
    config
}

#[tokio::test]
async fn the_harness_answers_with_verified_document_citations() {
    let dir = scratch("ok");
    let script = fake_claude(
        &dir,
        "Code 123456 [pay/README.md@v1]. Refunds use the feed [stack/docs/EVENTS.md@v1].",
    );
    let config = config(
        &dir,
        &script,
        &[("ANTHROPIC_API_KEY", "test-key-not-a-real-one")],
    );
    let answer = agent::ask::<docs_rag_rs::llm::anthropic::AnthropicClient, _>(
        None,
        &Docs,
        &config,
        "What is the 3-D Secure code?",
    )
    .await
    .unwrap();
    assert!(!answer.refused, "{answer:?}");
    assert_eq!(answer.strategy, Strategy::Harness);
    assert_eq!(
        answer.answer,
        "Code 123456 [pay/README.md@v1]. Refunds use the feed."
    );
    assert_eq!(
        answer.dropped_citations,
        ["stack/docs/EVENTS.md@v1"],
        "never touched by the harness"
    );
    assert_eq!(answer.retrieved[0].citation, "pay/README.md@v1");
    assert_eq!(answer.tool_calls[0].name, "Grep");
    assert_eq!(answer.cost_usd, Some(0.042));
    assert_eq!(answer.rounds, 3);

    let args = std::fs::read_to_string(dir.join("args")).unwrap();
    for expected in [
        "-p",
        "--bare",
        "Read,Grep,Glob",
        "--strict-mcp-config",
        "stream-json",
    ] {
        assert!(
            args.lines().any(|l| l == expected),
            "{expected} missing: {args}"
        );
    }
    let env = std::fs::read_to_string(dir.join("env")).unwrap();
    assert!(env.contains("ANTHROPIC_API_KEY=test-key-not-a-real-one"));
    assert!(
        !env.contains("ANTHROPIC_BASE_URL"),
        "the parent environment is cleared"
    );
    assert!(!env.contains("CLAUDECODE"));
    let stdin = std::fs::read_to_string(dir.join("stdin")).unwrap();
    assert_eq!(stdin, "What is the 3-D Secure code?");
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn a_subscription_token_is_passed_without_bare_mode() {
    let dir = scratch("token");
    let script = fake_claude(&dir, "Code 123456 [pay/README.md@v1].");
    let config = config(
        &dir,
        &script,
        &[
            ("CLAUDE_CODE_OAUTH_TOKEN", "test-token-not-a-real-one"),
            ("ANTHROPIC_API_KEY", "test-key-not-a-real-one"),
        ],
    );
    agent::ask::<docs_rag_rs::llm::anthropic::AnthropicClient, _>(None, &Docs, &config, "q")
        .await
        .unwrap();
    let env = std::fs::read_to_string(dir.join("env")).unwrap();
    assert!(env.contains("CLAUDE_CODE_OAUTH_TOKEN=test-token-not-a-real-one"));
    assert!(!env.contains("ANTHROPIC_API_KEY"), "only one credential");
    let args = std::fs::read_to_string(dir.join("args")).unwrap();
    assert!(!args.lines().any(|l| l == "--bare"));
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn a_missing_workspace_or_executable_is_a_clear_error() {
    let mut config = Config::from_map(&HashMap::new()).unwrap().llm;
    config.strategy = Strategy::Harness;
    let error =
        agent::ask::<docs_rag_rs::llm::anthropic::AnthropicClient, _>(None, &Docs, &config, "q")
            .await
            .unwrap_err();
    assert!(
        error.to_string().contains("RAG_HARNESS_WORKSPACE"),
        "{error}"
    );

    let dir = scratch("missing");
    config.harness.workspace = Some(dir.clone());
    config.harness.command = dir.join("no-such-claude").display().to_string();
    let error =
        agent::ask::<docs_rag_rs::llm::anthropic::AnthropicClient, _>(None, &Docs, &config, "q")
            .await
            .unwrap_err();
    assert!(
        error.to_string().contains("cannot start the harness"),
        "{error}"
    );
    std::fs::remove_dir_all(dir).unwrap();
}
