//! The answer evaluation end to end: a fake `claude` answers over the fixture knowledge base and
//! an in-process fake judge grades; the report, a rejected key stopping the run, and the judge
//! check.

#![cfg(unix)]

mod common;

use std::sync::atomic::{AtomicUsize, Ordering};

use docs_rag_rs::eval::answers::{self, AnswerReport, Options};
use docs_rag_rs::eval::check::{self, Cases};
use docs_rag_rs::eval::judge::Verdict;
use docs_rag_rs::eval::{self, Golden, Question};
use docs_rag_rs::llm::{LlmError, Provider};
use serde_json::{Value, json};

/// Grades every fact present and no forbidden claim made; a refusal makes no claims.
#[derive(Default)]
struct Judge {
    calls: AtomicUsize,
    reject: bool,
}

fn listed(user: &str, tag: &str) -> Vec<String> {
    let start = user.find(&format!("<{tag}>\n")).unwrap() + tag.len() + 3;
    let end = user.find(&format!("</{tag}>")).unwrap();
    user[start..end]
        .lines()
        .filter_map(|l| l.strip_prefix("- "))
        .map(str::to_owned)
        .collect()
}

#[expect(
    clippy::unused_async_trait_impl,
    reason = "the trait is async; the fake answers at once"
)]
impl Provider for Judge {
    async fn messages(&self, body: &Value) -> Result<Value, LlmError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        if self.reject {
            return Err(LlmError::Rejected {
                status: 401,
                kind: "authentication_error".into(),
            });
        }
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
        Ok(json!({
            "model": "claude-haiku-5-5",
            "stop_reason": "end_turn",
            "content": [{"type": "text", "text": judgement.to_string()}],
            "usage": {"input_tokens": 1000, "output_tokens": 100}
        }))
    }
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
  split: holdout
  question: How do I deploy with Helm?
  forbidden: ["there is a Helm chart"]
"#,
        "test",
    )
    .unwrap()
    .questions
}

fn options() -> Options {
    Options {
        judge_model: "claude-haiku-5-5".into(),
        concurrency: 2,
    }
}

#[tokio::test]
async fn questions_are_answered_graded_and_reported() {
    let dir = common::scratch("eval");
    let (kb, _) = common::build(&dir);
    let script = common::fake_claude(
        &dir,
        &common::result_event(
            "Use 4000 0000 0000 3220 and the code 123456 [pay/README.md#test-cards@v1.1.0].",
            false,
        ),
    );
    let config = common::llm_config(&[
        ("ANTHROPIC_API_KEY", "test-key-not-a-real-one"),
        ("RAG_HARNESS_CLAUDE", &script.display().to_string()),
    ]);
    let judge = Judge::default();
    let results = answers::run(&kb, &config, &judge, &questions(), &options())
        .await
        .unwrap();
    assert_eq!(results.len(), 2);
    for r in &results {
        assert_eq!(r.verdict, Some(Verdict::Correct), "{r:?}");
        assert_eq!(r.cost_usd, Some(0.042), "the harness's own figure");
        assert!(r.judge_cost_usd.is_some());
    }
    let q1 = &results[0];
    assert_eq!(q1.retrieval_recall, Some(1.0));
    assert_eq!(q1.first_relevant, Some(1));
    assert!(q1.cites_expected);
    assert_eq!(q1.verified_citations, 1);
    assert!(results[1].refused);
    assert_eq!(judge.calls.load(Ordering::SeqCst), 2);

    let report = AnswerReport::new(&config, "claude-haiku-5-5", "test", results);
    let run = &report.runs["harness"];
    assert_eq!(run.in_scope.correct, 1);
    assert_eq!(run.out_of_scope.correct, 1);
    assert_eq!(run.false_refusals, 0);
    assert_eq!(run.citation_validity, Some(1.0));
    let markdown = report.markdown();
    assert!(markdown.contains("| Metric | harness |"), "{markdown}");
    assert!(!markdown.contains("## Answers that were not correct"));
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn a_rejected_key_stops_the_run() {
    let dir = common::scratch("eval-reject");
    let (kb, _) = common::build(&dir);
    let script = common::fake_claude(
        &dir,
        &common::result_event("Code [pay/README.md@v1.1.0].", false),
    );
    let config = common::llm_config(&[
        ("ANTHROPIC_API_KEY", "test-key-not-a-real-one"),
        ("RAG_HARNESS_CLAUDE", &script.display().to_string()),
    ]);
    let judge = Judge {
        reject: true,
        ..Judge::default()
    };
    let mut options = options();
    options.concurrency = 1;
    let error = answers::run(&kb, &config, &judge, &questions(), &options)
        .await
        .unwrap_err();
    assert!(error.to_string().contains("ANTHROPIC_API_KEY"), "{error}");
    assert_eq!(
        judge.calls.load(Ordering::SeqCst),
        1,
        "no question after the first"
    );
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn the_keyless_search_evaluation_scores_the_fixture() {
    let dir = common::scratch("eval-search");
    let (kb, _) = common::build(&dir);
    let report = eval::retrieval(
        &kb,
        &Golden {
            questions: questions(),
        },
    );
    assert_eq!(report.in_scope, 1);
    assert!((report.recall_at_10 - 1.0).abs() < 1e-9, "{report:?}");
    std::fs::remove_dir_all(dir).unwrap();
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
    let report = check::run(&Judge::default(), "claude-haiku-5-5", &cases)
        .await
        .unwrap();
    assert_eq!(report.cases, 2);
    assert!((report.verdict_agreement - 0.5).abs() < 1e-9);
    assert!((report.faithfulness_agreement - 0.5).abs() < 1e-9);
    assert!(report.markdown().contains("## Disagreements"));
}
