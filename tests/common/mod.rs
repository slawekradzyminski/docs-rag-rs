//! A small knowledge base built from two fake repositories, and a fake `claude` executable that
//! prints a scripted stream of Claude Code events.

#![allow(dead_code, reason = "each test file uses its own part of the fixture")]

use std::collections::HashMap;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};

use docs_rag_rs::config::{Config, LlmConfig};
use docs_rag_rs::corpus::{Checkout, RepoSpec};
use docs_rag_rs::kb::{self, BuildReport, Kb};

pub const EVENTS: &str = "# Events\n\nCommerce events.\n\n## Transport\n\nSet `EVENTS_TRANSPORT` to `feed` (default) or `broker`.\n";
pub const CARDS: &str =
    "# Test cards\n\nCard 4000 0000 0000 3220 needs 3-D Secure with the code 123456.\n";
pub const PAY: &str = "# Payments\n\nCards only.\n\n## Test cards\n\nCard 4000 0000 0000 3220 requires 3-D Secure; the code is 123456.\n\n## Refunds\n\nRefunds travel over the event feed.\n";

/// A fresh folder under the system temp dir.
pub fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "docs-rag-test-{name}-{}",
        uuid::Uuid::new_v4().simple()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn write(root: &Path, path: &str, text: &str) {
    let file = root.join(path);
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(file, text).unwrap();
}

fn checkout(root: PathBuf, name: &str, version: &str, include: &[&str]) -> Checkout {
    Checkout {
        root,
        spec: RepoSpec {
            name: name.into(),
            url: format!("https://example.test/{name}.git"),
            git_ref: version.into(),
            include: include.iter().map(|i| (*i).to_owned()).collect(),
            exclude: vec![],
        },
        commit: "0123456789abcdef0123456789abcdef01234567".into(),
        version: version.into(),
    }
}

/// Two repositories in `dir/src`, built into `dir/kb`.
pub fn build(dir: &Path) -> (Kb, BuildReport) {
    let stack = dir.join("src/stack");
    write(&stack, "docs/EVENTS.md", EVENTS);
    write(&stack, "docs/CARDS.md", CARDS);
    write(
        &stack,
        "docker-compose.yml",
        "services:\n  backend:\n    image: backend:1\n",
    );
    write(&stack, "src/main.rs", "fn main() {}\n");
    let key = format!("sk-ant-{}", "x9".repeat(20));
    write(
        &stack,
        "docs/SETUP.md",
        &format!("# Setup\n\n## Key\n\nexport ANTHROPIC_API_KEY={key}\n"),
    );
    std::fs::write(stack.join("logo.png"), [0x89_u8, 0x50, 0xff, 0xfe, 0x00]).unwrap();
    write(&stack, "bundle.js", &"x".repeat(600 * 1024));
    let pay = dir.join("src/pay");
    write(&pay, "README.md", PAY);
    let checkouts = [
        checkout(stack, "stack", "v2.0.0", &["**"]),
        checkout(pay, "pay", "v1.1.0", &["README.md"]),
    ];
    let out = dir.join("kb");
    let report = kb::build(&checkouts, &out).unwrap();
    (Kb::open(&out).unwrap(), report)
}

pub fn llm_config(pairs: &[(&str, &str)]) -> LlmConfig {
    let env: HashMap<String, String> = pairs
        .iter()
        .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
        .collect();
    Config::from_map(&env).unwrap().llm
}

/// The `result` event of a run.
pub fn result_event(text: &str, is_error: bool) -> String {
    serde_json::json!({
        "type": "result", "subtype": if is_error { "error" } else { "success" },
        "is_error": is_error, "result": text, "num_turns": 3, "total_cost_usd": 0.042,
        "usage": {"input_tokens": 5, "output_tokens": 50, "cache_read_input_tokens": 1000, "cache_creation_input_tokens": 200}
    })
    .to_string()
}

/// A fake `claude` in `dir` that records its arguments, environment and stdin, greps
/// `pay/README.md`, then prints `result` (a `result` event line). Answers about Helm with the
/// refusal sentence instead.
pub fn fake_claude(dir: &Path, result: &str) -> PathBuf {
    fake_claude_with_tools(dir, result, r#"["Glob","Grep","Read"]"#)
}

/// [`fake_claude`] whose `init` event offers `tools` (a JSON array).
pub fn fake_claude_with_tools(dir: &Path, result: &str, tools: &str) -> PathBuf {
    let script = dir.join("claude");
    let refusal = result_event(docs_rag_rs::answer::REFUSAL, false);
    let body = format!(
        r#"#!/bin/sh
printf '%s\n' "$@" > "{dir}/args"
env > "{dir}/env"
question=$(cat)
printf '%s' "$question" > "{dir}/stdin"
pwd > "{dir}/cwd"
echo '{{"type":"system","subtype":"init","tools":{tools}}}'
echo '{{"type":"assistant","message":{{"model":"claude-sonnet-5-5","content":[{{"type":"tool_use","id":"a","name":"Grep","input":{{"pattern":"3-D Secure"}}}}]}}}}'
echo '{{"type":"user","message":{{"content":[{{"type":"tool_result","tool_use_id":"a","content":"pay/README.md:7: Card 4000 0000 0000 3220"}}]}}}}'
case "$question" in *Helm*) echo '{refusal}' ;; *) echo '{result}' ;; esac
"#,
        dir = dir.display(),
    );
    std::fs::write(&script, body).unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    script
}
