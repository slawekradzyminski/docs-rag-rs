//! The answer evaluation end to end against an in-process fake Messages API and an in-memory
//! library: both strategies, the judge, the report, and a rejected key stopping the run.

use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};

use docs_rag_rs::agent::Library;
use docs_rag_rs::config::{Config, LlmConfig, Strategy};
use docs_rag_rs::eval::answers::{self, AnswerReport, Options};
use docs_rag_rs::eval::check::{self, Cases};
use docs_rag_rs::eval::judge::Verdict;
use docs_rag_rs::eval::{Golden, Question};
use docs_rag_rs::index::{Hit, SourceInfo, citation};
use docs_rag_rs::llm::{LlmError, Provider};
use serde_json::{Value, json};

fn hit(repo: &str, path: &str, anchor: &str, content: &str) -> Hit {
    Hit {
        chunk_id: 0,
        repo: repo.into(),
        path: path.into(),
        title: path.into(),
        heading_path: vec![anchor.into()],
        anchor: anchor.into(),
        version: "v1".into(),
        citation: citation(repo, path, anchor, "v1"),
        content: content.into(),
        token_count: 20,
        score: 0.5,
        text_rank: Some(1),
        identifier_rank: None,
    }
}

struct Docs(Vec<Hit>);

impl Docs {
    fn new() -> Self {
        Self(vec![
            hit(
                "pay",
                "README.md",
                "test-cards",
                "Card 4000 0000 0000 3220 requires 3-D Secure; the code is 123456.",
            ),
            hit(
                "stack",
                "docs/EVENTS.md",
                "transport",
                "EVENTS_TRANSPORT is feed.",
            ),
        ])
    }
}

#[expect(
    clippy::unused_async_trait_impl,
    reason = "the trait is async; the fake answers at once"
)]
impl Library for Docs {
    async fn search(&self, _: &str, _: Option<&str>, limit: usize) -> Result<Vec<Hit>, String> {
        Ok(self.0.iter().take(limit).cloned().collect())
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
        Ok(self.0.clone())
    }
}

/// Answers like the model and grades like the judge. The answer for a question about Helm is
/// the refusal; any other question gets the 3-D Secure answer with a citation.
#[derive(Default)]
struct Fake {
    calls: AtomicUsize,
    reject: bool,
}

const ANSWER: &str = "Use 4000 0000 0000 3220 and the code 123456 [pay/README.md#test-cards@v1].";

fn listed(user: &str, tag: &str) -> Vec<String> {
    let start = user.find(&format!("<{tag}>\n")).unwrap() + tag.len() + 3;
    let end = user.find(&format!("</{tag}>")).unwrap();
    user[start..end]
        .lines()
        .filter_map(|l| l.strip_prefix("- "))
        .map(str::to_owned)
        .collect()
}

fn text(stop: &str, content: &Value) -> Value {
    json!({
        "model": "claude-sonnet-5-5",
        "stop_reason": stop,
        "content": content,
        "usage": {"input_tokens": 1000, "output_tokens": 100, "cache_read_input_tokens": 0, "cache_creation_input_tokens": 0}
    })
}

impl Fake {
    fn judge(body: &Value) -> Value {
        let user = body["messages"][0]["content"].as_str().unwrap();
        let refused = user.contains("does not cover");
        let judgement = json!({
            "facts": listed(user, "required_facts").iter().map(|f| json!({"fact": f, "present": true})).collect::<Vec<_>>(),
            "forbidden": listed(user, "forbidden_claims").iter().map(|c| json!({"claim": c, "made": false})).collect::<Vec<_>>(),
            "claims_total": if refused { 0 } else { 2 },
            "unsupported": [],
            "refused": refused,
            "rationale": "fine"
        });
        let mut response = text(
            "end_turn",
            &json!([{"type": "text", "text": judgement.to_string()}]),
        );
        response["model"] = json!("claude-haiku-5-5");
        response
    }

    fn answer(body: &Value) -> Value {
        let messages = body["messages"].as_array().unwrap();
        let question = messages[0]["content"].as_str().unwrap_or_default();
        let reply = if question.contains("Helm") {
            docs_rag_rs::agent::REFUSAL.to_owned()
        } else {
            ANSWER.to_owned()
        };
        if body.get("tools").is_some() && messages.len() == 1 {
            return text(
                "tool_use",
                &json!([{"type": "tool_use", "id": "t1", "name": "search_docs", "input": {"query": question}}]),
            );
        }
        text("end_turn", &json!([{"type": "text", "text": reply}]))
    }
}

#[expect(
    clippy::unused_async_trait_impl,
    reason = "the trait is async; the fake answers at once"
)]
impl Provider for Fake {
    async fn messages(&self, body: &Value) -> Result<Value, LlmError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        if self.reject {
            return Err(LlmError::Rejected {
                status: 401,
                kind: "authentication_error".into(),
            });
        }
        if body.pointer("/output_config/format").is_some() {
            Ok(Self::judge(body))
        } else {
            Ok(Self::answer(body))
        }
    }
}

fn config() -> LlmConfig {
    let env: HashMap<String, String> = [("ANTHROPIC_API_KEY", "test-key-not-a-real-one")]
        .iter()
        .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
        .collect();
    Config::from_map(&env).unwrap().llm
}

fn questions() -> Vec<Question> {
    Golden::parse(
        r#"
- id: q1
  category: single-fact
  question: Which card triggers 3-D Secure?
  expected: [pay/README.md]
  facts: ["4000 0000 0000 3220", "123456"]
- id: q2
  category: out-of-scope
  lang: en
  split: holdout
  question: How do I deploy with Helm?
  forbidden: ["there is a Helm chart"]
"#,
        "test",
    )
    .unwrap()
    .questions
}

fn options(strategies: Vec<Strategy>) -> Options {
    Options {
        strategies,
        judge_model: "claude-haiku-5-5".into(),
        concurrency: 2,
    }
}

#[tokio::test]
async fn both_strategies_are_answered_graded_and_reported() {
    let fake = Fake::default();
    let questions = questions();
    let results = answers::run(
        &fake,
        &fake,
        &Docs::new(),
        &config(),
        &questions,
        &options(vec![
            Strategy::Agentic,
            Strategy::SingleShot,
            Strategy::FullContext,
        ]),
    )
    .await
    .unwrap();
    assert_eq!(results.len(), 6);
    for r in &results {
        assert_eq!(r.verdict, Some(Verdict::Correct), "{r:?}");
        assert!(r.error.is_none());
        assert!(r.cost_usd.is_some() && r.judge_cost_usd.is_some());
    }
    let agentic = results
        .iter()
        .find(|r| r.id == "q1" && r.strategy == Strategy::Agentic)
        .unwrap();
    assert_eq!(agentic.retrieval_recall, Some(1.0));
    assert_eq!(agentic.first_relevant, Some(1));
    assert!(agentic.cites_expected);
    assert_eq!(agentic.verified_citations, 1);
    let full = results
        .iter()
        .find(|r| r.id == "q1" && r.strategy == Strategy::FullContext)
        .unwrap();
    assert_eq!(
        full.retrieval_recall, None,
        "full context retrieves everything"
    );
    let single = results
        .iter()
        .find(|r| r.id == "q1" && r.strategy == Strategy::SingleShot)
        .unwrap();
    assert_eq!(
        single.retrieval_recall,
        Some(1.0),
        "single shot keeps its hits"
    );
    assert_eq!(single.tool_calls, 0);
    assert!(results.iter().any(|r| r.id == "q2" && r.refused));

    let report = AnswerReport::new(&config(), "claude-haiku-5-5", "test", results);
    let agentic = &report.strategies["agentic"];
    assert_eq!(agentic.in_scope.correct, 1);
    assert_eq!(agentic.out_of_scope.correct, 1);
    assert_eq!(agentic.false_refusals, 0);
    assert!((agentic.fact_coverage - 1.0).abs() < 1e-9);
    assert_eq!(agentic.citation_validity, Some(1.0));
    let markdown = report.markdown();
    assert!(
        markdown.contains("| Metric | agentic | single-shot | full-context |"),
        "{markdown}"
    );
    assert!(!markdown.contains("## Answers that were not correct"));
    // Two answer calls (agentic) or one (single shot, full context), one judge call, per question.
    assert_eq!(fake.calls.load(Ordering::SeqCst), 2 * 3 + 2 * 2 + 2 * 2);
}

#[tokio::test]
async fn a_rejected_key_stops_the_run() {
    let fake = Fake {
        reject: true,
        ..Fake::default()
    };
    let error = answers::run(
        &fake,
        &fake,
        &Docs::new(),
        &config(),
        &questions(),
        &options(vec![Strategy::Agentic]),
    )
    .await
    .unwrap_err();
    assert!(error.to_string().contains("ANTHROPIC_API_KEY"), "{error}");
    assert_eq!(
        fake.calls.load(Ordering::SeqCst),
        1,
        "no question after the first"
    );
}

#[tokio::test]
async fn the_judge_check_reports_agreement() {
    let cases = Cases::parse(
        r#"
- id: c1
  note: right
  question: Which card?
  facts: ["4000 0000 0000 3220"]
  answer: "4000 0000 0000 3220"
  label: correct
  faithful: true
- id: c2
  note: the fake judge misses this one
  question: Which card?
  facts: ["4000 0000 0000 3220"]
  answer: "0002"
  label: incorrect
  faithful: false
"#,
        "test",
    )
    .unwrap();
    let report = check::run(&Fake::default(), "claude-haiku-5-5", &cases)
        .await
        .unwrap();
    assert_eq!(report.cases, 2);
    assert!((report.verdict_agreement - 0.5).abs() < 1e-9);
    assert!((report.faithfulness_agreement - 0.5).abs() < 1e-9);
    assert!(report.markdown().contains("## Disagreements"));
}
