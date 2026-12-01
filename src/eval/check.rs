//! Checks the judge against hand-labelled answers (`eval/judge-check.yaml`): each case is a
//! question, an answer, the excerpts it cites, and the verdict and faithfulness a careful reader
//! gives it. Many cases are deliberate corruptions of a correct answer (a wrong value, a missing
//! fact, an invented claim), so their labels hold by construction. The report says how often the
//! judge agrees.

use std::fmt::Write as _;
use std::path::Path;

use serde::{Deserialize, Serialize};

use super::EvalError;
use super::judge::{self, JudgeInput, Verdict};
use crate::llm::{LlmError, Provider, Usage, pricing};

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Excerpt {
    pub cite: String,
    pub text: String,
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Case {
    pub id: String,
    /// What the case tests, for the report.
    pub note: String,
    pub question: String,
    #[serde(default)]
    pub facts: Vec<String>,
    #[serde(default)]
    pub forbidden: Vec<String>,
    #[serde(default)]
    pub out_of_scope: bool,
    /// Whether the system flagged the answer as a refusal.
    #[serde(default)]
    pub refused: bool,
    pub answer: String,
    #[serde(default)]
    pub excerpts: Vec<Excerpt>,
    pub label: Verdict,
    /// Every claim of the answer is supported by the excerpts.
    pub faithful: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cases(pub Vec<Case>);

impl Cases {
    pub fn parse(text: &str, path: &str) -> Result<Self, EvalError> {
        let invalid = |message: String| EvalError::Invalid {
            path: path.to_owned(),
            message,
        };
        let cases: Vec<Case> = serde_yaml_ng::from_str(text).map_err(|e| invalid(e.to_string()))?;
        let mut ids = std::collections::HashSet::new();
        for case in &cases {
            if !ids.insert(&case.id) {
                return Err(invalid(format!("case id {} is used twice", case.id)));
            }
        }
        Ok(Self(cases))
    }

    pub fn load(path: &Path) -> Result<Self, EvalError> {
        let text = std::fs::read_to_string(path).map_err(|source| EvalError::Read {
            path: path.display().to_string(),
            source,
        })?;
        Self::parse(&text, &path.display().to_string())
    }
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct CaseResult {
    pub id: String,
    pub note: String,
    pub label: Verdict,
    pub verdict: Option<Verdict>,
    pub faithful: bool,
    pub judged_faithful: Option<bool>,
    pub unsupported: Vec<String>,
    pub rationale: String,
    pub error: Option<String>,
}

impl CaseResult {
    pub fn verdict_agrees(&self) -> bool {
        self.verdict == Some(self.label)
    }

    pub fn faithfulness_agrees(&self) -> bool {
        self.judged_faithful == Some(self.faithful)
    }
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct CheckReport {
    pub judge_model: String,
    pub cases: usize,
    pub verdict_agreement: f64,
    pub faithfulness_agreement: f64,
    pub usage: Usage,
    pub cost_usd: Option<f64>,
    pub results: Vec<CaseResult>,
}

/// Grades every case with the judge.
pub async fn run<P: Provider>(
    provider: &P,
    model: &str,
    cases: &Cases,
) -> Result<CheckReport, LlmError> {
    let mut results = Vec::with_capacity(cases.0.len());
    let mut usage = Usage::default();
    for case in &cases.0 {
        let input = JudgeInput {
            question: case.question.clone(),
            facts: case.facts.clone(),
            forbidden: case.forbidden.clone(),
            answer: case.answer.clone(),
            excerpts: case
                .excerpts
                .iter()
                .map(|e| (e.cite.clone(), e.text.clone()))
                .collect(),
        };
        let mut result = CaseResult {
            id: case.id.clone(),
            note: case.note.clone(),
            label: case.label,
            verdict: None,
            faithful: case.faithful,
            judged_faithful: None,
            unsupported: Vec::new(),
            rationale: String::new(),
            error: None,
        };
        match judge::judge(provider, model, &input).await {
            Ok((judgement, used)) => {
                usage.add(used);
                result.verdict = Some(judge::verdict(case.out_of_scope, case.refused, &judgement));
                result.judged_faithful = Some(judgement.unsupported.is_empty());
                result.unsupported = judgement.unsupported;
                result.rationale = judgement.rationale;
            }
            Err(e @ (LlmError::MissingKey | LlmError::Rejected { .. })) => return Err(e),
            Err(e) => result.error = Some(e.to_string()),
        }
        tracing::info!(
            "{}: label {:?}, judge {:?}",
            result.id,
            result.label,
            result.verdict
        );
        results.push(result);
    }
    let agree = results.iter().filter(|r| r.verdict_agrees()).count();
    let faithful = results.iter().filter(|r| r.faithfulness_agrees()).count();
    Ok(CheckReport {
        judge_model: model.to_owned(),
        cases: results.len(),
        verdict_agreement: super::ratio(agree, results.len()),
        faithfulness_agreement: super::ratio(faithful, results.len()),
        cost_usd: pricing::cost(model, &usage),
        usage,
        results,
    })
}

fn name(verdict: Option<Verdict>) -> &'static str {
    match verdict {
        Some(Verdict::Correct) => "correct",
        Some(Verdict::Partial) => "partial",
        Some(Verdict::Incorrect) => "incorrect",
        None => "error",
    }
}

impl CheckReport {
    pub fn markdown(&self) -> String {
        let mut out = format!(
            "# Judge check\n\nJudge `{}` on {} hand-labelled cases: verdict agreement {:.1} %, \
faithfulness agreement {:.1} %, cost {}.\n\n",
            self.judge_model,
            self.cases,
            self.verdict_agreement * 100.0,
            self.faithfulness_agreement * 100.0,
            self.cost_usd
                .map_or_else(|| "n/a".to_owned(), |c| format!("${c:.3}"))
        );
        out.push_str("| Case | What it tests | Label | Judge | Faithful (label / judge) |\n");
        out.push_str("| --- | --- | --- | --- | --- |\n");
        for r in &self.results {
            let mark = |ok: bool| if ok { "" } else { " ✗" };
            let _ = writeln!(
                out,
                "| {} | {} | {} | {}{} | {} / {}{} |",
                r.id,
                r.note,
                name(Some(r.label)),
                name(r.verdict),
                mark(r.verdict_agrees()),
                r.faithful,
                r.judged_faithful
                    .map_or_else(|| "error".to_owned(), |f| f.to_string()),
                mark(r.faithfulness_agrees()),
            );
        }
        let disagreements: Vec<&CaseResult> = self
            .results
            .iter()
            .filter(|r| !r.verdict_agrees() || !r.faithfulness_agrees())
            .collect();
        if !disagreements.is_empty() {
            out.push_str("\n## Disagreements\n\n");
            for r in disagreements {
                let _ = write!(out, "- **{}**: {}", r.id, r.rationale.replace('\n', " "));
                if !r.unsupported.is_empty() {
                    let _ = write!(out, " Unsupported: {}.", r.unsupported.join("; "));
                }
                if let Some(error) = &r.error {
                    let _ = write!(out, " Error: {error}.");
                }
                out.push('\n');
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_judge_check_in_the_repository_is_valid_and_balanced() {
        let cases = Cases::load(Path::new("eval/judge-check.yaml")).unwrap();
        assert!(cases.0.len() >= 12, "{}", cases.0.len());
        for label in [Verdict::Correct, Verdict::Partial, Verdict::Incorrect] {
            assert!(
                cases.0.iter().any(|c| c.label == label),
                "no {label:?} case"
            );
        }
        assert!(cases.0.iter().any(|c| !c.faithful));
        assert!(cases.0.iter().any(|c| c.out_of_scope));
    }

    #[test]
    fn duplicate_ids_are_rejected() {
        let twice = "- {id: a, note: n, question: q, answer: x, label: correct, faithful: true}\n- {id: a, note: n, question: q, answer: x, label: correct, faithful: true}\n";
        assert!(Cases::parse(twice, "c").is_err());
    }
}
