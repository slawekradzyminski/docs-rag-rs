//! The harness against a fake `claude` executable: the command line, the cleared environment,
//! the credentials, citation checking against the documents it touched, and the reported cost.

#![cfg(unix)]

mod common;

use docs_rag_rs::harness::{self, HarnessError};
use docs_rag_rs::llm::LlmError;

#[tokio::test]
async fn the_harness_answers_with_verified_citations() {
    let dir = common::scratch("harness");
    let (kb, _) = common::build(&dir);
    let script = common::fake_claude(
        &dir,
        &common::result_event(
            "Code 123456 [pay/README.md#test-cards@v1.1.0]. Refunds use the feed [stack/docs/EVENTS.md@v2.0.0]. Old [pay/README.md@v0.9].",
            false,
        ),
    );
    let config = common::llm_config(&[
        ("ANTHROPIC_API_KEY", "test-key-not-a-real-one"),
        ("RAG_HARNESS_CLAUDE", &script.display().to_string()),
    ]);
    let answer = harness::answer(&kb, &config, "What is the 3-D Secure code?")
        .await
        .unwrap();
    assert!(!answer.refused, "{answer:?}");
    assert_eq!(
        answer.answer,
        "Code 123456 [pay/README.md#test-cards@v1.1.0]. Refunds use the feed. Old."
    );
    assert_eq!(
        answer.dropped_citations,
        ["stack/docs/EVENTS.md@v2.0.0", "pay/README.md@v0.9"],
        "never consulted; wrong version"
    );
    assert_eq!(answer.consulted, ["pay/README.md"]);
    assert_eq!(answer.tool_calls[0].name, "Grep");
    assert_eq!(answer.cost_usd, Some(0.042));
    assert_eq!(answer.turns, 3);
    assert_eq!(answer.model.as_deref(), Some("claude-sonnet-5-5"));

    let args = std::fs::read_to_string(dir.join("args")).unwrap();
    for expected in [
        "-p",
        "Read,Grep,Glob",
        "--strict-mcp-config",
        "stream-json",
        "--max-budget-usd",
    ] {
        assert!(
            args.lines().any(|l| l == expected),
            "{expected} missing: {args}"
        );
    }
    assert!(
        args.contains("pay @v1.1.0"),
        "the versions are in the system prompt"
    );
    assert!(!args.lines().any(|l| l == "--bare"), "bare mode drops Grep");
    let env = std::fs::read_to_string(dir.join("env")).unwrap();
    assert!(env.contains("ANTHROPIC_API_KEY=test-key-not-a-real-one"));
    for switch in [
        "CLAUDE_CODE_DISABLE_CLAUDE_MDS=1",
        "CLAUDE_CODE_DISABLE_AUTO_MEMORY=1",
    ] {
        assert!(env.lines().any(|l| l == switch), "{switch} missing");
    }
    let home = env
        .lines()
        .find_map(|l| l.strip_prefix("HOME="))
        .expect("HOME is set");
    assert!(home.contains("docs-rag-home-"), "a private HOME: {home}");
    assert!(
        !std::path::Path::new(home).exists(),
        "the private HOME is removed after the run"
    );
    assert!(
        !env.contains("ANTHROPIC_BASE_URL"),
        "the parent environment is cleared"
    );
    assert!(!env.contains("CLAUDECODE"));
    assert_eq!(
        std::fs::read_to_string(dir.join("stdin")).unwrap(),
        "What is the 3-D Secure code?"
    );
    let cwd = std::fs::read_to_string(dir.join("cwd")).unwrap();
    assert!(cwd.trim().ends_with("/kb"), "{cwd}");
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn a_refusal_names_the_searched_repositories() {
    let dir = common::scratch("refusal");
    let (kb, _) = common::build(&dir);
    let script = common::fake_claude(&dir, &common::result_event("unused", false));
    let config = common::llm_config(&[
        ("ANTHROPIC_API_KEY", "test-key-not-a-real-one"),
        ("RAG_HARNESS_CLAUDE", &script.display().to_string()),
    ]);
    let answer = harness::answer(&kb, &config, "How do I deploy with Helm?")
        .await
        .unwrap();
    assert!(answer.refused);
    assert_eq!(
        answer.answer,
        "The documentation does not cover this question. Searched: stack, pay."
    );
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn a_subscription_token_is_the_only_credential() {
    let dir = common::scratch("token");
    let (kb, _) = common::build(&dir);
    let script = common::fake_claude(
        &dir,
        &common::result_event("Code 123456 [pay/README.md@v1.1.0].", false),
    );
    let config = common::llm_config(&[
        ("CLAUDE_CODE_OAUTH_TOKEN", "test-token-not-a-real-one"),
        ("ANTHROPIC_API_KEY", "test-key-not-a-real-one"),
        ("RAG_HARNESS_CLAUDE", &script.display().to_string()),
    ]);
    harness::answer(&kb, &config, "q").await.unwrap();
    let env = std::fs::read_to_string(dir.join("env")).unwrap();
    assert!(env.contains("CLAUDE_CODE_OAUTH_TOKEN=test-token-not-a-real-one"));
    assert!(!env.contains("ANTHROPIC_API_KEY"), "only one credential");
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn a_run_without_grep_and_glob_fails_instead_of_answering() {
    let dir = common::scratch("tools");
    let (kb, _) = common::build(&dir);
    let script = common::fake_claude_with_tools(
        &dir,
        &common::result_event("Code 123456 [pay/README.md@v1.1.0].", false),
        r#"["Bash","Edit","Read"]"#,
    );
    let config = common::llm_config(&[
        ("ANTHROPIC_API_KEY", "test-key-not-a-real-one"),
        ("RAG_HARNESS_CLAUDE", &script.display().to_string()),
    ]);
    let error = harness::answer(&kb, &config, "q").await.unwrap_err();
    assert_eq!(
        error.to_string(),
        "the harness failed: Claude Code did not provide the tools Grep, Glob"
    );
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn credential_problems_and_a_missing_cli_are_named() {
    let dir = common::scratch("errors");
    let (kb, _) = common::build(&dir);
    let script = common::fake_claude(
        &dir,
        &common::result_event("Not logged in · Please run /login", true),
    );
    let config = common::llm_config(&[("RAG_HARNESS_CLAUDE", &script.display().to_string())]);
    let error = harness::answer(&kb, &config, "q").await.unwrap_err();
    assert!(
        matches!(error, HarnessError::Llm(LlmError::MissingKey)),
        "{error}"
    );
    assert!(error.to_string().contains("ANTHROPIC_API_KEY"), "{error}");

    let script = common::fake_claude(
        &dir,
        &common::result_event("Invalid API key · Fix external API key", true),
    );
    let config = common::llm_config(&[
        ("ANTHROPIC_API_KEY", "test-key-not-a-real-one"),
        ("RAG_HARNESS_CLAUDE", &script.display().to_string()),
    ]);
    let error = harness::answer(&kb, &config, "q").await.unwrap_err();
    assert!(
        matches!(error, HarnessError::Llm(LlmError::Rejected { .. })),
        "{error}"
    );

    let config = common::llm_config(&[
        ("ANTHROPIC_API_KEY", "test-key-not-a-real-one"),
        ("RAG_HARNESS_CLAUDE", "/nonexistent/claude"),
    ]);
    let error = harness::answer(&kb, &config, "q").await.unwrap_err();
    assert!(
        error.to_string().starts_with("cannot start the harness"),
        "{error}"
    );
    std::fs::remove_dir_all(dir).unwrap();
}
