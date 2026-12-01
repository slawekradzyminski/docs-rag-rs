//! The answer evaluation: every question through the harness with a real model, graded by the
//! LLM judge (`judge.rs`). It reports answer correctness, fact coverage, forbidden claims,
//! faithfulness to the cited excerpts, citation validity, refusal accuracy, how many expected
//! documents the harness consulted, tokens, cost and latency.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::time::Instant;

use futures_util::StreamExt as _;
use serde::Serialize;

use super::judge::{self, JudgeInput, Judgement, Verdict};
use super::{Question, matches_citation};
use crate::answer::Answer;
use crate::config::LlmConfig;
use crate::harness::{self, HarnessError};
use crate::kb::Kb;
use crate::llm::{LlmError, Provider, Usage, pricing};

/// The label of a run in the report.
pub const RUN: &str = "harness";

pub struct Options {
    pub judge_model: String,
    /// Questions answered at the same time.
    pub concurrency: usize,
}

/// One question answered and graded.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Graded {
    pub id: String,
    pub category: String,
    pub split: String,
    pub lang: String,
    pub question: String,
    /// Which run it belongs to (a column of the report).
    pub run: String,
    pub answer: Option<String>,
    pub refused: bool,
    pub verdict: Option<Verdict>,
    pub judgement: Option<Judgement>,
    pub citations: usize,
    pub verified_citations: usize,
    /// A verified citation points at an expected document.
    pub cites_expected: bool,
    /// Expected documents among the documents the harness consulted.
    pub retrieval_recall: Option<f64>,
    /// 1-based position, in the order consulted, of the first expected document.
    pub first_relevant: Option<usize>,
    pub rounds: u32,
    pub tool_calls: usize,
    pub usage: Usage,
    pub cost_usd: Option<f64>,
    pub latency_ms: u64,
    pub judge_usage: Usage,
    pub judge_cost_usd: Option<f64>,
    pub error: Option<String>,
}

impl Graded {
    fn out_of_scope(&self) -> bool {
        self.category == "out-of-scope"
    }
}

fn retrieval(question: &Question, answer: &Answer) -> (Option<f64>, Option<usize>) {
    if question.expected.is_empty() {
        return (None, None);
    }
    let found = question
        .expected
        .iter()
        .filter(|e| {
            answer
                .consulted
                .iter()
                .any(|c| matches_citation(e, &format!("{c}@v")))
        })
        .count();
    let first = answer
        .consulted
        .iter()
        .position(|c| {
            question
                .expected
                .iter()
                .any(|e| matches_citation(e, &format!("{c}@v")))
        })
        .map(|i| i + 1);
    (Some(super::ratio(found, question.expected.len())), first)
}

fn failed(question: &Question, latency_ms: u64, error: String) -> Graded {
    Graded {
        id: question.id.clone(),
        category: question.category.clone(),
        split: question.split.clone(),
        lang: question.lang.clone(),
        question: question.question.clone(),
        run: RUN.to_owned(),
        answer: None,
        refused: false,
        verdict: None,
        judgement: None,
        citations: 0,
        verified_citations: 0,
        cites_expected: false,
        retrieval_recall: None,
        first_relevant: None,
        rounds: 0,
        tool_calls: 0,
        usage: Usage::default(),
        cost_usd: None,
        latency_ms,
        judge_usage: Usage::default(),
        judge_cost_usd: None,
        error: Some(error),
    }
}

fn fatal(error: &HarnessError) -> bool {
    matches!(
        error,
        HarnessError::Llm(LlmError::MissingKey | LlmError::Rejected { .. })
            | HarnessError::Start { .. }
    )
}

/// Answers and grades one question. Errors other than a missing or rejected credential, or a
/// harness that cannot start, are recorded on the result instead of stopping the run.
async fn one<J: Provider>(
    kb: &Kb,
    config: &LlmConfig,
    judge_provider: &J,
    judge_model: &str,
    question: &Question,
) -> Result<Graded, HarnessError> {
    let started = Instant::now();
    let asked = harness::answer(kb, config, &question.question).await;
    let latency_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
    let answer = match asked {
        Ok(answer) => answer,
        Err(e) if fatal(&e) => return Err(e),
        Err(e) => return Ok(failed(question, latency_ms, e.to_string())),
    };
    let verified: Vec<&str> = answer
        .citations
        .iter()
        .filter(|c| c.verified)
        .map(|c| c.citation.as_str())
        .collect();
    let input = JudgeInput {
        question: question.question.clone(),
        facts: question.facts.clone(),
        forbidden: question.forbidden.clone(),
        answer: answer.answer.clone(),
        excerpts: verified
            .iter()
            .filter_map(|c| kb.excerpt(c).map(|t| ((*c).to_owned(), t)))
            .collect(),
    };
    let (retrieval_recall, first_relevant) = retrieval(question, &answer);
    let model = answer.model.clone().unwrap_or_else(|| config.model.clone());
    let mut graded = Graded {
        id: question.id.clone(),
        category: question.category.clone(),
        split: question.split.clone(),
        lang: question.lang.clone(),
        question: question.question.clone(),
        run: RUN.to_owned(),
        answer: Some(answer.answer.clone()),
        refused: answer.refused,
        verdict: None,
        judgement: None,
        citations: answer.citations.len(),
        verified_citations: verified.len(),
        cites_expected: verified
            .iter()
            .any(|c| question.expected.iter().any(|e| matches_citation(e, c))),
        retrieval_recall,
        first_relevant,
        rounds: answer.turns,
        tool_calls: answer.tool_calls.len(),
        usage: answer.usage,
        // The harness reports its own cost (several models may answer inside it).
        cost_usd: answer
            .cost_usd
            .or_else(|| pricing::cost(&model, &answer.usage)),
        latency_ms,
        judge_usage: Usage::default(),
        judge_cost_usd: None,
        error: None,
    };
    match judge::judge(judge_provider, judge_model, &input).await {
        Ok((judgement, usage)) => {
            graded.verdict = Some(judge::verdict(
                question.category == "out-of-scope",
                answer.refused,
                &judgement,
            ));
            graded.judgement = Some(judgement);
            graded.judge_cost_usd = pricing::cost(judge_model, &usage);
            graded.judge_usage = usage;
        }
        Err(e @ (LlmError::MissingKey | LlmError::Rejected { .. })) => return Err(e.into()),
        Err(e) => graded.error = Some(format!("judge: {e}")),
    }
    Ok(graded)
}

/// Today's date in UTC, `YYYY-MM-DD` (the civil-from-days algorithm; no date library needed).
fn today() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    civil(i64::try_from(secs / 86_400).unwrap_or(0))
}

/// Days since 1970-01-01 as `YYYY-MM-DD`.
fn civil(days: i64) -> String {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!("{year:04}-{month:02}-{day:02}")
}

/// Runs `questions` through the harness and grades each answer.
pub async fn run<'q, J: Provider>(
    kb: &Kb,
    config: &LlmConfig,
    judge_provider: &J,
    questions: &'q [Question],
    options: &Options,
) -> Result<Vec<Graded>, HarnessError> {
    let grade =
        |question: &'q Question| one(kb, config, judge_provider, &options.judge_model, question);
    let mut results = Vec::with_capacity(questions.len());
    let mut stream = futures_util::stream::iter(questions)
        .map(grade)
        .buffered(options.concurrency.max(1));
    while let Some(graded) = stream.next().await {
        let graded = graded?;
        tracing::info!("{}: {:?}", graded.id, graded.verdict);
        results.push(graded);
    }
    Ok(results)
}

#[derive(Debug, Clone, Default, Serialize, PartialEq)]
pub struct Slice {
    pub questions: usize,
    pub correct: usize,
    pub partial: usize,
    pub incorrect: usize,
}

impl Slice {
    fn add(&mut self, verdict: Option<Verdict>) {
        self.questions += 1;
        match verdict {
            Some(Verdict::Correct) => self.correct += 1,
            Some(Verdict::Partial) => self.partial += 1,
            Some(Verdict::Incorrect) | None => self.incorrect += 1,
        }
    }

    pub fn accuracy(&self) -> f64 {
        super::ratio(self.correct, self.questions)
    }
}

/// The figures for one run.
#[derive(Debug, Clone, Default, Serialize, PartialEq)]
pub struct Summary {
    pub questions: usize,
    pub errors: usize,
    /// In-scope questions: correct, partial, incorrect.
    pub in_scope: Slice,
    /// Required facts present, over all in-scope required facts.
    pub fact_coverage: f64,
    /// Answers making at least one forbidden claim.
    pub forbidden_answers: usize,
    /// Mean share of supported claims, over answers that make claims.
    pub faithfulness: Option<f64>,
    /// Answers with at least one unsupported claim.
    pub unfaithful_answers: usize,
    /// Verified citations over all citations the model wrote.
    pub citation_validity: Option<f64>,
    /// In-scope answers citing at least one expected document.
    pub cites_expected: f64,
    /// Out-of-scope questions refused (and no forbidden claim).
    pub out_of_scope: Slice,
    /// In-scope questions refused.
    pub false_refusals: usize,
    pub retrieval_recall: Option<f64>,
    pub retrieval_mrr: Option<f64>,
    pub mean_rounds: f64,
    pub usage: Usage,
    pub cost_usd: Option<f64>,
    pub judge_cost_usd: Option<f64>,
    pub latency_p50_ms: u64,
    pub latency_p95_ms: u64,
    pub by_category: BTreeMap<String, Slice>,
    pub by_lang: BTreeMap<String, Slice>,
    pub by_split: BTreeMap<String, Slice>,
}

fn mean(values: &[f64]) -> Option<f64> {
    #[expect(clippy::cast_precision_loss, reason = "a few hundred values at most")]
    let n = values.len() as f64;
    (!values.is_empty()).then(|| values.iter().sum::<f64>() / n)
}

fn percentile(sorted: &[u64], p: f64) -> u64 {
    if sorted.is_empty() {
        return 0;
    }
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        clippy::cast_precision_loss,
        reason = "an index into a short list"
    )]
    let index = ((sorted.len() - 1) as f64 * p).round() as usize;
    sorted[index]
}

fn sum_costs<'a>(costs: impl Iterator<Item = Option<f64>> + 'a) -> Option<f64> {
    costs.sum()
}

/// Summarizes one run's results.
pub fn summarize(results: &[&Graded]) -> Summary {
    let mut summary = Summary {
        questions: results.len(),
        errors: results.iter().filter(|r| r.error.is_some()).count(),
        ..Summary::default()
    };
    let (mut facts, mut present) = (0, 0);
    let (mut citations, mut verified) = (0, 0);
    let mut faithfulness = Vec::new();
    let mut recalls = Vec::new();
    let mut reciprocal = Vec::new();
    let mut cites_expected = 0;
    let mut rounds = Vec::new();
    for r in results {
        if r.out_of_scope() {
            summary.out_of_scope.add(r.verdict);
        } else {
            summary.in_scope.add(r.verdict);
            summary
                .by_category
                .entry(r.category.clone())
                .or_default()
                .add(r.verdict);
            summary
                .by_lang
                .entry(r.lang.clone())
                .or_default()
                .add(r.verdict);
            summary
                .by_split
                .entry(r.split.clone())
                .or_default()
                .add(r.verdict);
            if r.refused {
                summary.false_refusals += 1;
            }
            if r.cites_expected {
                cites_expected += 1;
            }
            if let Some(recall) = r.retrieval_recall {
                recalls.push(recall);
                reciprocal.push(r.first_relevant.map_or(0.0, |rank| {
                    #[expect(clippy::cast_precision_loss, reason = "a small rank")]
                    let rank = rank as f64;
                    1.0 / rank
                }));
            }
        }
        citations += r.citations;
        verified += r.verified_citations;
        rounds.push(f64::from(r.rounds));
        summary.usage.add(r.usage);
        if let Some(j) = &r.judgement {
            if !r.out_of_scope() {
                facts += j.facts.len();
                present += j.facts_present();
            }
            if j.forbidden_made() > 0 {
                summary.forbidden_answers += 1;
            }
            if !r.refused
                && let Some(f) = j.faithfulness()
            {
                faithfulness.push(f);
                if !j.unsupported.is_empty() {
                    summary.unfaithful_answers += 1;
                }
            }
        }
    }
    summary.fact_coverage = super::ratio(present, facts);
    summary.faithfulness = mean(&faithfulness);
    summary.citation_validity = (citations > 0).then(|| super::ratio(verified, citations));
    summary.cites_expected = super::ratio(cites_expected, summary.in_scope.questions);
    summary.retrieval_recall = mean(&recalls);
    summary.retrieval_mrr = mean(&reciprocal);
    summary.mean_rounds = mean(&rounds).unwrap_or(0.0);
    summary.cost_usd = sum_costs(results.iter().map(|r| r.cost_usd));
    summary.judge_cost_usd = sum_costs(results.iter().map(|r| r.judge_cost_usd));
    let mut latencies: Vec<u64> = results
        .iter()
        .filter(|r| r.error.is_none())
        .map(|r| r.latency_ms)
        .collect();
    latencies.sort_unstable();
    summary.latency_p50_ms = percentile(&latencies, 0.5);
    summary.latency_p95_ms = percentile(&latencies, 0.95);
    summary
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct AnswerReport {
    pub date: String,
    pub model: String,
    pub effort: String,
    pub judge_model: String,
    pub golden: String,
    /// One column per run label.
    pub runs: BTreeMap<String, Summary>,
    pub results: Vec<Graded>,
}

impl AnswerReport {
    pub fn new(config: &LlmConfig, judge_model: &str, golden: &str, results: Vec<Graded>) -> Self {
        let mut runs = BTreeMap::new();
        let mut labels: Vec<&str> = results.iter().map(|r| r.run.as_str()).collect();
        labels.sort_unstable();
        labels.dedup();
        for label in labels {
            let of: Vec<&Graded> = results.iter().filter(|r| r.run == label).collect();
            runs.insert(label.to_owned(), summarize(&of));
        }
        Self {
            date: today(),
            model: config.model.clone(),
            effort: config.effort.clone(),
            judge_model: judge_model.to_owned(),
            golden: golden.to_owned(),
            runs,
            results,
        }
    }

    #[expect(
        clippy::too_many_lines,
        reason = "one table after another; splitting it hides the layout"
    )]
    pub fn markdown(&self) -> String {
        let names: Vec<&String> = self.runs.keys().collect();
        let mut out = format!(
            "# Answer evaluation, {}\n\nModel `{}` (effort `{}`), judge `{}`, dataset `{}`.\n\n",
            self.date, self.model, self.effort, self.judge_model, self.golden
        );
        let header = |out: &mut String, first: &str| {
            let _ = write!(out, "| {first} |");
            for name in &names {
                let _ = write!(out, " {name} |");
            }
            out.push_str("\n| --- |");
            for _ in &names {
                out.push_str(" ---: |");
            }
            out.push('\n');
        };
        let row = |out: &mut String, label: &str, f: &dyn Fn(&Summary) -> String| {
            let _ = write!(out, "| {label} |");
            for name in &names {
                let _ = write!(out, " {} |", f(&self.runs[*name]));
            }
            out.push('\n');
        };
        let pct = |v: f64| format!("{:.1} %", v * 100.0);
        let opt_pct = |v: Option<f64>| v.map_or_else(|| "n/a".to_owned(), pct);
        let dollars = |v: Option<f64>| v.map_or_else(|| "n/a".to_owned(), |d| format!("${d:.2}"));
        out.push_str("## Summary\n\n");
        header(&mut out, "Metric");
        row(&mut out, "Questions (errors)", &|s| {
            format!("{} ({})", s.questions, s.errors)
        });
        row(&mut out, "In-scope correct", &|s| {
            format!(
                "{} ({}/{})",
                pct(s.in_scope.accuracy()),
                s.in_scope.correct,
                s.in_scope.questions
            )
        });
        row(&mut out, "In-scope partial / incorrect", &|s| {
            format!("{} / {}", s.in_scope.partial, s.in_scope.incorrect)
        });
        row(
            &mut out,
            "Required facts present",
            &|s| pct(s.fact_coverage),
        );
        row(&mut out, "Answers with a forbidden claim", &|s| {
            s.forbidden_answers.to_string()
        });
        row(&mut out, "Faithfulness (supported claims)", &|s| {
            opt_pct(s.faithfulness)
        });
        row(&mut out, "Answers with an unsupported claim", &|s| {
            s.unfaithful_answers.to_string()
        });
        row(&mut out, "Citation validity", &|s| {
            opt_pct(s.citation_validity)
        });
        row(&mut out, "Cites an expected document", &|s| {
            pct(s.cites_expected)
        });
        row(&mut out, "Out-of-scope refused", &|s| {
            format!(
                "{} ({}/{})",
                pct(s.out_of_scope.accuracy()),
                s.out_of_scope.correct,
                s.out_of_scope.questions
            )
        });
        row(&mut out, "False refusals (in scope)", &|s| {
            s.false_refusals.to_string()
        });
        row(&mut out, "Retrieval recall (agent's chunks)", &|s| {
            opt_pct(s.retrieval_recall)
        });
        row(&mut out, "Retrieval MRR (agent's chunks)", &|s| {
            s.retrieval_mrr
                .map_or_else(|| "n/a".to_owned(), |v| format!("{v:.3}"))
        });
        row(&mut out, "Mean tool rounds", &|s| {
            format!("{:.2}", s.mean_rounds)
        });
        row(&mut out, "Input tokens (uncached)", &|s| {
            s.usage.input_tokens.to_string()
        });
        row(&mut out, "Cache write / read tokens", &|s| {
            format!(
                "{} / {}",
                s.usage.cache_creation_input_tokens, s.usage.cache_read_input_tokens
            )
        });
        row(&mut out, "Output tokens", &|s| {
            s.usage.output_tokens.to_string()
        });
        row(&mut out, "Answer cost", &|s| dollars(s.cost_usd));
        row(&mut out, "Answer cost per question", &|s| {
            #[expect(clippy::cast_precision_loss, reason = "a small count")]
            let n = s.questions.max(1) as f64;
            dollars(s.cost_usd.map(|c| c / n))
        });
        row(&mut out, "Judge cost", &|s| dollars(s.judge_cost_usd));
        row(&mut out, "Latency p50 / p95", &|s| {
            format!(
                "{:.1} s / {:.1} s",
                Duration::ms(s.latency_p50_ms),
                Duration::ms(s.latency_p95_ms)
            )
        });
        out.push('\n');
        let slices = |out: &mut String,
                      title: &str,
                      pick: &dyn Fn(&Summary) -> &BTreeMap<String, Slice>| {
            let mut keys: Vec<&String> = self.runs.values().flat_map(|s| pick(s).keys()).collect();
            keys.sort();
            keys.dedup();
            let _ = writeln!(out, "## In-scope correct by {title}\n");
            header(out, title);
            for key in keys {
                row(out, key, &|s| {
                    pick(s).get(key).map_or_else(
                        || "n/a".to_owned(),
                        |slice| {
                            format!(
                                "{} ({}/{})",
                                pct(slice.accuracy()),
                                slice.correct,
                                slice.questions
                            )
                        },
                    )
                });
            }
            out.push('\n');
        };
        slices(&mut out, "category", &|s| &s.by_category);
        slices(&mut out, "language", &|s| &s.by_lang);
        slices(&mut out, "split", &|s| &s.by_split);
        let misses: Vec<&Graded> = self
            .results
            .iter()
            .filter(|r| r.verdict != Some(Verdict::Correct))
            .collect();
        if !misses.is_empty() {
            out.push_str("## Answers that were not correct\n\n");
            for r in misses {
                let verdict = r.verdict.map_or("error", |v| match v {
                    Verdict::Correct => "correct",
                    Verdict::Partial => "partial",
                    Verdict::Incorrect => "incorrect",
                });
                let _ = write!(
                    out,
                    "- **{}** ({}, {}, {}): {}",
                    r.id,
                    r.run.as_str(),
                    r.category,
                    verdict,
                    r.question
                );
                if let Some(error) = &r.error {
                    let _ = write!(out, " — error: {error}");
                }
                if let Some(j) = &r.judgement {
                    let missing: Vec<&str> = j
                        .facts
                        .iter()
                        .filter(|f| !f.present)
                        .map(|f| f.fact.as_str())
                        .collect();
                    if !missing.is_empty() {
                        let _ = write!(out, " — missing: {}", missing.join("; "));
                    }
                    let made: Vec<&str> = j
                        .forbidden
                        .iter()
                        .filter(|f| f.made)
                        .map(|f| f.claim.as_str())
                        .collect();
                    if !made.is_empty() {
                        let _ = write!(out, " — forbidden: {}", made.join("; "));
                    }
                    if r.refused {
                        out.push_str(" — refused");
                    }
                    let _ = write!(out, " — judge: {}", j.rationale.replace('\n', " "));
                }
                out.push('\n');
            }
            out.push('\n');
        }
        let unfaithful: Vec<&Graded> = self
            .results
            .iter()
            .filter(|r| {
                !r.refused
                    && r.judgement
                        .as_ref()
                        .is_some_and(|j| !j.unsupported.is_empty())
            })
            .collect();
        if !unfaithful.is_empty() {
            out.push_str("## Claims the cited excerpts do not support\n\n");
            for r in unfaithful {
                let j = r.judgement.as_ref().expect("filtered");
                let _ = writeln!(
                    out,
                    "- **{}** ({}): {}",
                    r.id,
                    r.run.as_str(),
                    j.unsupported.join("; ").replace('\n', " ")
                );
            }
            out.push('\n');
        }
        out
    }
}

/// Milliseconds as seconds, for the report.
struct Duration;

impl Duration {
    #[expect(clippy::cast_precision_loss, reason = "latencies are small")]
    fn ms(ms: u64) -> f64 {
        ms as f64 / 1000.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::eval::judge::{FactCheck, ForbiddenCheck};
    use std::collections::HashMap;

    fn graded(id: &str, category: &str, run: &str, verdict: Verdict) -> Graded {
        let mut g = failed(
            &Question {
                id: id.into(),
                category: category.into(),
                question: "q".into(),
                expected: vec![],
                facts: vec![],
                forbidden: vec![],
                split: "tuning".into(),
                lang: "en".into(),
                evidence: None,
            },
            1000,
            String::new(),
        );
        g.run = run.to_owned();
        g.error = None;
        g.verdict = Some(verdict);
        g.refused = category == "out-of-scope";
        g.judgement = Some(Judgement {
            facts: vec![FactCheck {
                fact: "f".into(),
                present: verdict != Verdict::Incorrect,
            }],
            forbidden: vec![ForbiddenCheck {
                claim: "c".into(),
                made: false,
            }],
            claims_total: 2,
            unsupported: if verdict == Verdict::Partial {
                vec!["x".into()]
            } else {
                vec![]
            },
            refused: g.refused,
            rationale: "r".into(),
        });
        g.cost_usd = Some(0.01);
        g.citations = 2;
        g.verified_citations = 1;
        g
    }

    #[test]
    fn days_become_dates() {
        assert_eq!(civil(0), "1970-01-01");
        assert_eq!(civil(11_016), "2000-02-29");
        assert_eq!(civil(20_788), "2026-12-01");
    }

    #[test]
    fn the_summary_separates_in_scope_and_out_of_scope() {
        let results = [
            graded("a", "single-fact", "harness", Verdict::Correct),
            graded("b", "single-fact", "harness", Verdict::Partial),
            graded("c", "multi-hop", "harness", Verdict::Incorrect),
            graded("d", "out-of-scope", "harness", Verdict::Correct),
        ];
        let refs: Vec<&Graded> = results.iter().collect();
        let s = summarize(&refs);
        assert_eq!(s.in_scope.questions, 3);
        assert_eq!(s.in_scope.correct, 1);
        assert_eq!(s.in_scope.partial, 1);
        assert_eq!(s.out_of_scope.correct, 1);
        assert!((s.fact_coverage - 2.0 / 3.0).abs() < 1e-9);
        assert_eq!(s.unfaithful_answers, 1);
        assert_eq!(s.citation_validity, Some(0.5));
        assert!((s.cost_usd.unwrap() - 0.04).abs() < 1e-9);
        assert_eq!(s.by_category["multi-hop"].incorrect, 1);
        assert_eq!(s.latency_p50_ms, 1000);
    }

    #[test]
    fn the_report_compares_runs_and_lists_misses() {
        let config = crate::config::Config::from_map(&HashMap::new())
            .unwrap()
            .llm;
        let report = AnswerReport::new(
            &config,
            "claude-haiku-5-5",
            "eval/golden.yaml",
            vec![
                graded("a", "single-fact", "harness", Verdict::Correct),
                graded("a", "single-fact", "other", Verdict::Partial),
            ],
        );
        let md = report.markdown();
        assert!(md.contains("| Metric | harness | other |"), "{md}");
        assert!(md.contains("**a** (other, single-fact, partial)"), "{md}");
        assert!(md.contains("## Claims the cited excerpts do not support"));
    }
}
