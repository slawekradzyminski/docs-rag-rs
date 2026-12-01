//! The `harness` strategy: Claude Code answers. `claude -p` runs headless in a workspace that
//! holds only the allowlisted documentation files, one folder per repository, with no tools but
//! `Read`, `Grep` and `Glob`; no index, no search of ours. Its stream of events
//! (`--output-format stream-json`) gives the answer, the tool calls, the files it touched, the
//! usage and the cost. Citations are document-level (`[repo/path@version]`) and are checked
//! against the files the harness actually read or found.
//!
//! The child process starts from an empty environment: only `PATH`, `HOME`, `USER`, `TMPDIR`,
//! `LANG` and the chosen credentials. Credentials, in order (`RAG_HARNESS_AUTH=auto`):
//! `CLAUDE_CODE_OAUTH_TOKEN` (a subscription token from `claude setup-token`),
//! `ANTHROPIC_API_KEY` (with `--bare`: no hooks, plugins, memory or CLAUDE.md), or the login of
//! the `claude` CLI on this machine.

use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::LazyLock;
use std::time::Duration;

use regex::Regex;
use serde_json::Value;
use tokio::io::AsyncReadExt as _;

use crate::agent::{self, AgentError, Answer, Draft, Library, Retrieved, ToolCall};
use crate::config::{HarnessAuth, LlmConfig};
use crate::corpus::{self, Manifest};
use crate::index::SourceInfo;
use crate::llm::{LlmError, Usage};

/// The longest one answer may take.
pub const TIMEOUT: Duration = Duration::from_secs(300);
/// The tools the harness gets: read-only, confined to the workspace.
pub const TOOLS: &str = "Read,Grep,Glob";

/// Copies the allowlisted files of every repository in `manifest` from `cache/<repo>` (as
/// `docs-rag ingest` fetched them) to `out/<repo>/<path>`. Returns the number of files.
pub fn prepare_workspace(manifest: &Manifest, cache: &Path, out: &Path) -> Result<usize, String> {
    let mut copied = 0;
    for spec in &manifest.repos {
        let root = cache.join(&spec.name);
        if !root.is_dir() {
            return Err(format!(
                "{} is missing: run `docs-rag ingest` first",
                root.display()
            ));
        }
        let files = corpus::select_files(&root, spec).map_err(|e| e.to_string())?;
        for file in files {
            let target = out.join(&spec.name).join(&file);
            if let Some(parent) = target.parent() {
                std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
            }
            std::fs::copy(root.join(&file), &target)
                .map_err(|e| format!("cannot copy {}/{file}: {e}", spec.name))?;
            copied += 1;
        }
    }
    Ok(copied)
}

fn instructions(sources: &[SourceInfo]) -> String {
    let versions: Vec<String> = sources
        .iter()
        .map(|s| format!("- {} → cite with @{}", s.repo, s.version))
        .collect();
    format!(
        "{}\n\nThe documentation is the working directory: one folder per repository \
(<repository>/<path>). Find what you need with Grep and Glob, read with Read. Cite documents, \
not sections: [<repository>/<path>@<version>], for example \
[payment-service-rs/README.md@v1.1.0], with the version of its repository:\n{}",
        agent::INSTRUCTIONS
            .replace("which you reach through tools", "which you reach with file tools")
            .replace(
                "- Search before you answer. Use search_docs, several times with different wording or a \
repository filter when the first results do not cover the question. Use read_document to read \
a whole document or one section, and list_sources to see what is indexed.\n",
                "- Search before you answer, with several patterns when the first do not find it.\n",
            )
            .replace(
                "with the citation id of the chunk it comes from, in square brackets, \
exactly as the tools print it, for example [payment-service-rs/README.md#test-cards@v1.1.0]",
                "with the document it comes from, in square brackets, as described below",
            ),
        versions.join("\n")
    )
}

/// The command line, without the question (which goes on stdin).
pub fn arguments(config: &LlmConfig, auth: HarnessAuth, system: &str) -> Vec<String> {
    let mut args: Vec<String> = [
        "-p",
        "--output-format",
        "stream-json",
        "--verbose",
        "--model",
        &config.model,
        "--tools",
        TOOLS,
        "--allowedTools",
        TOOLS,
        "--strict-mcp-config",
        "--setting-sources",
        "",
        "--no-session-persistence",
        "--system-prompt",
        system,
    ]
    .iter()
    .map(|a| (*a).to_owned())
    .collect();
    if auth == HarnessAuth::ApiKey {
        args.push("--bare".to_owned());
    }
    args
}

/// The credentials the child gets, as `RAG_HARNESS_AUTH` and the environment decide.
pub fn resolve_auth(config: &LlmConfig) -> HarnessAuth {
    match config.harness.auth {
        HarnessAuth::Auto if config.harness.oauth_token.is_some() => HarnessAuth::OauthToken,
        HarnessAuth::Auto if config.api_key.is_some() => HarnessAuth::ApiKey,
        HarnessAuth::Auto => HarnessAuth::Login,
        other => other,
    }
}

fn environment(config: &LlmConfig, auth: HarnessAuth) -> Result<HashMap<String, String>, LlmError> {
    let mut env: HashMap<String, String> = ["PATH", "HOME", "USER", "TMPDIR", "LANG"]
        .iter()
        .filter_map(|k| std::env::var(k).ok().map(|v| ((*k).to_owned(), v)))
        .collect();
    match auth {
        HarnessAuth::OauthToken => {
            let token = config
                .harness
                .oauth_token
                .as_ref()
                .ok_or(LlmError::MissingKey)?;
            env.insert("CLAUDE_CODE_OAUTH_TOKEN".into(), token.expose().to_owned());
        }
        HarnessAuth::ApiKey => {
            let key = config.api_key.as_ref().ok_or(LlmError::MissingKey)?;
            env.insert("ANTHROPIC_API_KEY".into(), key.expose().to_owned());
        }
        HarnessAuth::Login | HarnessAuth::Auto => {}
    }
    Ok(env)
}

/// What one run of the harness produced.
#[derive(Debug, Default, PartialEq)]
pub struct Run {
    pub text: String,
    pub is_error: bool,
    pub tool_calls: Vec<ToolCall>,
    /// `repo/path` of every document the harness read or a search listed.
    pub touched: BTreeSet<String>,
    pub usage: Usage,
    pub cost_usd: Option<f64>,
    pub turns: u32,
    pub model: Option<String>,
}

static PATH_IN_TEXT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?:^|[\s/:'\x22(\[])([A-Za-z0-9._-]+/[^\s:'\x22()\[\]]+\.(?:md|yml|yaml|json))")
        .expect("valid pattern")
});

/// `repo/path` mentions in `text` for the repositories in `repos`.
fn documents_in(text: &str, workspace: &str, repos: &[String]) -> Vec<String> {
    let text = text.replace(&format!("{workspace}/"), " ");
    PATH_IN_TEXT
        .captures_iter(&text)
        .map(|c| c[1].to_owned())
        .filter(|p| {
            p.split_once('/')
                .is_some_and(|(repo, _)| repos.iter().any(|r| r == repo))
        })
        .collect()
}

fn result_text(content: &Value) -> String {
    match content {
        Value::String(s) => s.clone(),
        Value::Array(blocks) => blocks
            .iter()
            .filter_map(|b| b.get("text").and_then(Value::as_str))
            .collect::<Vec<_>>()
            .join("\n"),
        _ => String::new(),
    }
}

/// Reads the `stream-json` events of one run.
pub fn parse(stream: &str, workspace: &str, repos: &[String]) -> Result<Run, LlmError> {
    let mut run = Run::default();
    let mut round = 0;
    let mut seen_result = false;
    for line in stream.lines().filter(|l| !l.trim().is_empty()) {
        let Ok(event) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        match event.get("type").and_then(Value::as_str) {
            Some("assistant") => {
                let blocks = event
                    .pointer("/message/content")
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default();
                let uses: Vec<&Value> = blocks
                    .iter()
                    .filter(|b| b.get("type").and_then(Value::as_str) == Some("tool_use"))
                    .collect();
                if !uses.is_empty() {
                    round += 1;
                }
                for block in uses {
                    let input = block.get("input").cloned().unwrap_or(Value::Null);
                    for doc in documents_in(&input.to_string(), workspace, repos) {
                        run.touched.insert(doc);
                    }
                    run.tool_calls.push(ToolCall {
                        round,
                        name: block
                            .get("name")
                            .and_then(Value::as_str)
                            .unwrap_or_default()
                            .to_owned(),
                        input,
                        results: 0,
                        error: None,
                    });
                }
                if run.model.is_none() {
                    run.model = event
                        .pointer("/message/model")
                        .and_then(Value::as_str)
                        .map(str::to_owned);
                }
            }
            Some("user") => {
                for block in event
                    .pointer("/message/content")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                    .filter(|b| b.get("type").and_then(Value::as_str) == Some("tool_result"))
                {
                    let text = result_text(block.get("content").unwrap_or(&Value::Null));
                    for doc in documents_in(&text, workspace, repos) {
                        run.touched.insert(doc);
                    }
                }
            }
            Some("result") => {
                seen_result = true;
                event
                    .get("result")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .clone_into(&mut run.text);
                run.is_error = event.get("is_error").and_then(Value::as_bool) == Some(true);
                run.cost_usd = event.get("total_cost_usd").and_then(Value::as_f64);
                run.turns = event
                    .get("num_turns")
                    .and_then(Value::as_u64)
                    .and_then(|n| u32::try_from(n).ok())
                    .unwrap_or(0);
                run.usage = Usage::from_response(&event);
            }
            _ => {}
        }
    }
    if !seen_result {
        return Err(LlmError::Malformed(
            "the harness ended without a result event".into(),
        ));
    }
    Ok(run)
}

async fn run_claude(
    config: &LlmConfig,
    workspace: &Path,
    system: &str,
    question: &str,
) -> Result<String, LlmError> {
    let auth = resolve_auth(config);
    let env = environment(config, auth)?;
    let mut child = tokio::process::Command::new(&config.harness.command)
        .args(arguments(config, auth, system))
        .current_dir(workspace)
        .env_clear()
        .envs(env)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(|e| {
            LlmError::Malformed(format!(
                "cannot start the harness {:?}: {e}",
                config.harness.command
            ))
        })?;
    {
        use tokio::io::AsyncWriteExt as _;
        let mut stdin = child.stdin.take().expect("piped");
        stdin
            .write_all(question.as_bytes())
            .await
            .map_err(|e| LlmError::Malformed(format!("cannot write to the harness: {e}")))?;
    }
    let mut stdout = child.stdout.take().expect("piped");
    let mut stderr = child.stderr.take().expect("piped");
    let collect = async {
        let mut out = String::new();
        let mut err = String::new();
        let (a, b) = tokio::join!(
            stdout.read_to_string(&mut out),
            stderr.read_to_string(&mut err)
        );
        a.and(b).map(|_| (out, err))
    };
    let (out, err) = tokio::time::timeout(TIMEOUT, collect)
        .await
        .map_err(|_| LlmError::Malformed(format!("the harness took longer than {TIMEOUT:?}")))?
        .map_err(|e| LlmError::Malformed(format!("cannot read the harness: {e}")))?;
    let status = child
        .wait()
        .await
        .map_err(|e| LlmError::Malformed(format!("the harness did not exit: {e}")))?;
    if !status.success() && !out.contains("\"type\":\"result\"") {
        let tail: String = err.lines().rev().take(5).collect::<Vec<_>>().join(" | ");
        return Err(LlmError::Malformed(format!(
            "the harness exited with {status}: {tail}"
        )));
    }
    Ok(out)
}

fn workspace(config: &LlmConfig) -> Result<PathBuf, AgentError> {
    config.harness.workspace.clone().ok_or_else(|| {
        AgentError::Library(
            "the harness strategy needs RAG_HARNESS_WORKSPACE (see `docs-rag workspace`)".into(),
        )
    })
}

/// Answers `question` with Claude Code over the workspace.
pub async fn answer<L: Library>(
    library: &L,
    config: &LlmConfig,
    question: &str,
    trace_id: String,
) -> Result<Answer, AgentError> {
    let workspace = workspace(config)?;
    let sources = agent::indexed_sources(library).await?;
    let repos: Vec<String> = sources.iter().map(|s| s.repo.clone()).collect();
    let versions: HashMap<&str, &str> = sources
        .iter()
        .map(|s| (s.repo.as_str(), s.version.as_str()))
        .collect();
    let system = instructions(&sources);
    let stream = run_claude(config, &workspace, &system, question).await?;
    let run = parse(&stream, &workspace.display().to_string(), &repos)?;
    if run.is_error {
        return Err(LlmError::Malformed(format!("the harness failed: {}", run.text)).into());
    }
    let retrieved: Vec<Retrieved> = run
        .touched
        .iter()
        .filter_map(|doc| {
            let repo = doc.split_once('/')?.0;
            Some(Retrieved {
                citation: format!("{doc}@{}", versions.get(repo)?),
                score: 0.0,
                tool_call: None,
            })
        })
        .collect();
    let mut answer = agent::finish(
        Draft {
            text: run.text,
            retrieved,
            tool_calls: run.tool_calls,
            searched: repos,
            usage: run.usage,
            rounds: run.turns,
            stop_reason: "end_turn".into(),
            model: run.model.unwrap_or_else(|| config.model.clone()),
        },
        config,
        trace_id,
    );
    answer.cost_usd = run.cost_usd;
    Ok(answer)
}

#[cfg(test)]
mod tests {
    use super::*;

    const WS: &str = "/tmp/ws";

    fn repos() -> Vec<String> {
        vec!["pay".into(), "stack".into()]
    }

    #[test]
    fn documents_are_found_in_paths_and_search_output() {
        let text = "/tmp/ws/pay/README.md\nstack/docs/EVENTS.md:12: EVENTS_TRANSPORT\nother/x.md ./notes.txt";
        assert_eq!(
            documents_in(text, WS, &repos()),
            ["pay/README.md", "stack/docs/EVENTS.md"]
        );
    }

    #[test]
    fn the_stream_gives_answer_tools_documents_and_cost() {
        let stream = [
            r#"{"type":"system","subtype":"init"}"#,
            r#"{"type":"assistant","message":{"model":"claude-sonnet-5-5","content":[{"type":"tool_use","id":"a","name":"Grep","input":{"pattern":"3-D Secure"}}]}}"#,
            r#"{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"a","content":"pay/README.md"}]}}"#,
            r#"{"type":"assistant","message":{"content":[{"type":"tool_use","id":"b","name":"Read","input":{"file_path":"/tmp/ws/stack/docs/EVENTS.md"}}]}}"#,
            r#"{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"b","content":[{"type":"text","text":"1\tEVENTS_TRANSPORT"}]}]}}"#,
            "not json",
            r#"{"type":"result","subtype":"success","is_error":false,"result":"Code 123456 [pay/README.md@v1].","num_turns":3,"total_cost_usd":0.05,"usage":{"input_tokens":10,"output_tokens":20,"cache_read_input_tokens":300,"cache_creation_input_tokens":40}}"#,
        ]
        .join("\n");
        let run = parse(&stream, WS, &repos()).unwrap();
        assert_eq!(run.text, "Code 123456 [pay/README.md@v1].");
        assert_eq!(run.tool_calls.len(), 2);
        assert_eq!(run.tool_calls[1].round, 2);
        assert_eq!(
            run.touched.iter().cloned().collect::<Vec<_>>(),
            ["pay/README.md", "stack/docs/EVENTS.md"]
        );
        assert_eq!(run.cost_usd, Some(0.05));
        assert_eq!(run.turns, 3);
        assert_eq!(run.usage.cache_read_input_tokens, 300);
        assert_eq!(run.model.as_deref(), Some("claude-sonnet-5-5"));
    }

    #[test]
    fn a_stream_without_a_result_is_an_error() {
        assert!(parse(r#"{"type":"system"}"#, WS, &repos()).is_err());
    }

    #[test]
    fn only_api_keys_get_bare_mode() {
        let config = crate::config::Config::from_map(&HashMap::new())
            .unwrap()
            .llm;
        assert!(arguments(&config, HarnessAuth::ApiKey, "s").contains(&"--bare".to_owned()));
        let login = arguments(&config, HarnessAuth::Login, "s");
        assert!(!login.contains(&"--bare".to_owned()));
        assert!(login.windows(2).any(|w| w[0] == "--tools" && w[1] == TOOLS));
        assert!(login.contains(&"--strict-mcp-config".to_owned()));
    }

    #[test]
    fn auto_auth_prefers_the_subscription_token_then_the_key_then_the_login() {
        let env = |pairs: &[(&str, &str)]| -> HashMap<String, String> {
            pairs
                .iter()
                .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
                .collect()
        };
        let config = |pairs| crate::config::Config::from_map(&env(pairs)).unwrap().llm;
        assert_eq!(
            resolve_auth(&config(&[
                ("CLAUDE_CODE_OAUTH_TOKEN", "t"),
                ("ANTHROPIC_API_KEY", "k")
            ])),
            HarnessAuth::OauthToken
        );
        assert_eq!(
            resolve_auth(&config(&[("ANTHROPIC_API_KEY", "k")])),
            HarnessAuth::ApiKey
        );
        assert_eq!(resolve_auth(&config(&[])), HarnessAuth::Login);
        assert_eq!(
            resolve_auth(&config(&[
                ("ANTHROPIC_API_KEY", "k"),
                ("RAG_HARNESS_AUTH", "login")
            ])),
            HarnessAuth::Login
        );
    }
}
