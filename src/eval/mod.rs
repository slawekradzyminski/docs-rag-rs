//! The golden dataset (`eval/golden.yaml`) and the retrieval evaluation: recall@5, recall@10
//! and MRR over the in-scope questions, per category. Out-of-scope questions have no expected
//! documents; retrieval-only reports what they return, and the answer evaluation (with a model)
//! checks that they are refused.

pub mod answers;
pub mod check;
pub mod judge;

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::Path;

use serde::{Deserialize, Serialize};
use sqlx::PgPool;

use crate::index;

#[derive(Debug, thiserror::Error)]
pub enum EvalError {
    #[error("cannot read {path}: {source}")]
    Read {
        path: String,
        source: std::io::Error,
    },
    #[error("invalid golden dataset {path}: {message}")]
    Invalid { path: String, message: String },
}

pub const CATEGORIES: [&str; 5] = [
    "single-fact",
    "multi-hop",
    "profile-version",
    "identifier",
    "out-of-scope",
];

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Question {
    pub id: String,
    pub category: String,
    pub question: String,
    /// Documents that must be retrieved: `repo/path`, or `repo/path#anchor` for one section.
    #[serde(default)]
    pub expected: Vec<String>,
    /// Facts a correct answer contains (checked by the answer evaluation, phase 5).
    #[serde(default)]
    pub facts: Vec<String>,
    /// Claims a correct answer must not make (phase 5).
    #[serde(default)]
    pub forbidden: Vec<String>,
    /// `tuning` (the questions retrieval was tuned on) or `holdout` (written later, unseen).
    #[serde(default = "tuning")]
    pub split: String,
    /// The language of the question: `en` or `pl`.
    #[serde(default = "english")]
    pub lang: String,
    /// Where the answer is stated, for reviewers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub evidence: Option<String>,
}

fn tuning() -> String {
    "tuning".to_owned()
}

fn english() -> String {
    "en".to_owned()
}

pub const SPLITS: [&str; 2] = ["tuning", "holdout"];
pub const LANGS: [&str; 2] = ["en", "pl"];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Golden {
    pub questions: Vec<Question>,
}

impl Golden {
    pub fn parse(text: &str, path: &str) -> Result<Self, EvalError> {
        let invalid = |message: String| EvalError::Invalid {
            path: path.to_owned(),
            message,
        };
        let questions: Vec<Question> =
            serde_yaml_ng::from_str(text).map_err(|e| invalid(e.to_string()))?;
        let mut ids = std::collections::HashSet::new();
        for question in &questions {
            if !ids.insert(&question.id) {
                return Err(invalid(format!(
                    "question id {} is used twice",
                    question.id
                )));
            }
            if !CATEGORIES.contains(&question.category.as_str()) {
                return Err(invalid(format!(
                    "{}: unknown category {:?}",
                    question.id, question.category
                )));
            }
            let out_of_scope = question.category == "out-of-scope";
            if out_of_scope != question.expected.is_empty() {
                return Err(invalid(format!(
                    "{}: out-of-scope questions have no expected documents, the others have some",
                    question.id
                )));
            }
            if !SPLITS.contains(&question.split.as_str()) {
                return Err(invalid(format!(
                    "{}: unknown split {:?}",
                    question.id, question.split
                )));
            }
            if !LANGS.contains(&question.lang.as_str()) {
                return Err(invalid(format!(
                    "{}: unknown language {:?}",
                    question.id, question.lang
                )));
            }
            if !out_of_scope && question.facts.is_empty() {
                return Err(invalid(format!(
                    "{}: in-scope questions list the facts a correct answer contains",
                    question.id
                )));
            }
            if let Some(bad) = question.expected.iter().find(|e| !e.contains('/')) {
                return Err(invalid(format!(
                    "{}: expected {bad:?} is not repo/path",
                    question.id
                )));
            }
        }
        Ok(Self { questions })
    }

    pub fn load(path: &Path) -> Result<Self, EvalError> {
        let text = std::fs::read_to_string(path).map_err(|source| EvalError::Read {
            path: path.display().to_string(),
            source,
        })?;
        Self::parse(&text, &path.display().to_string())
    }
}

/// Does a hit satisfy an expectation? An expectation is `repo/path`, `repo/path#anchor`, or
/// several of them separated by ` | ` when the answer is in each of those documents.
pub fn matches(expected: &str, hit: &index::Hit) -> bool {
    expected
        .split(" | ")
        .any(|alternative| matches_one(alternative.trim(), hit))
}

fn matches_one(expected: &str, hit: &index::Hit) -> bool {
    matches_parts(expected, &hit.repo, &hit.path, &hit.anchor)
}

fn matches_parts(expected: &str, repo: &str, path: &str, anchor: &str) -> bool {
    let (document, wanted) = match expected.split_once('#') {
        Some((document, wanted)) => (document, Some(wanted)),
        None => (expected, None),
    };
    let Some(rest) = document
        .strip_prefix(repo)
        .and_then(|p| p.strip_prefix('/'))
    else {
        return false;
    };
    rest == path && wanted.is_none_or(|a| a == anchor)
}

/// [`matches`] for a citation string (`repo/path#anchor@version` or `repo/path@version`).
pub fn matches_citation(expected: &str, citation: &str) -> bool {
    let Some((located, _version)) = citation.rsplit_once('@') else {
        return false;
    };
    let (document, anchor) = located.split_once('#').unwrap_or((located, ""));
    let Some((repo, path)) = document.split_once('/') else {
        return false;
    };
    expected
        .split(" | ")
        .any(|alternative| matches_parts(alternative.trim(), repo, path, anchor))
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct QuestionResult {
    pub id: String,
    pub category: String,
    pub split: String,
    pub lang: String,
    pub question: String,
    pub expected: Vec<String>,
    /// Citations of the top 10 chunks.
    pub retrieved: Vec<String>,
    pub recall_at_5: f64,
    pub recall_at_10: f64,
    /// 1-based rank of the first chunk matching any expected document.
    pub first_relevant: Option<usize>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct CategoryScore {
    pub questions: usize,
    pub recall_at_5: f64,
    pub recall_at_10: f64,
    pub mrr: f64,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct RetrievalReport {
    pub in_scope: usize,
    pub out_of_scope: usize,
    pub recall_at_5: f64,
    pub recall_at_10: f64,
    pub mrr: f64,
    pub categories: BTreeMap<String, CategoryScore>,
    /// In-scope scores by `lang:<lang>` and `split:<split>`.
    pub groups: BTreeMap<String, CategoryScore>,
    pub results: Vec<QuestionResult>,
}

#[expect(
    clippy::cast_precision_loss,
    reason = "counts are small; f64 is exact for them"
)]
pub(crate) fn ratio(part: usize, whole: usize) -> f64 {
    if whole == 0 {
        0.0
    } else {
        part as f64 / whole as f64
    }
}

fn recall(expected: &[String], hits: &[index::Hit]) -> f64 {
    let found = expected
        .iter()
        .filter(|e| hits.iter().any(|h| matches(e, h)))
        .count();
    ratio(found, expected.len())
}

/// Scores one question's ranked hits.
pub fn score(question: &Question, hits: &[index::Hit]) -> QuestionResult {
    let top5 = &hits[..hits.len().min(5)];
    let top10 = &hits[..hits.len().min(10)];
    QuestionResult {
        id: question.id.clone(),
        category: question.category.clone(),
        split: question.split.clone(),
        lang: question.lang.clone(),
        question: question.question.clone(),
        expected: question.expected.clone(),
        retrieved: top10.iter().map(|h| h.citation.clone()).collect(),
        recall_at_5: recall(&question.expected, top5),
        recall_at_10: recall(&question.expected, top10),
        first_relevant: hits
            .iter()
            .position(|h| question.expected.iter().any(|e| matches(e, h)))
            .map(|i| i + 1),
    }
}

#[expect(
    clippy::cast_precision_loss,
    reason = "ranks are small; f64 is exact for them"
)]
fn mean(results: &[&QuestionResult]) -> CategoryScore {
    let n = results.len();
    let sum = |f: &dyn Fn(&QuestionResult) -> f64| results.iter().map(|r| f(r)).sum::<f64>();
    let avg = |total: f64| if n == 0 { 0.0 } else { total / n as f64 };
    CategoryScore {
        questions: n,
        recall_at_5: avg(sum(&|r| r.recall_at_5)),
        recall_at_10: avg(sum(&|r| r.recall_at_10)),
        mrr: avg(sum(&|r| {
            r.first_relevant.map_or(0.0, |rank| 1.0 / rank as f64)
        })),
    }
}

/// Builds the report from per-question results.
pub fn summarize(results: Vec<QuestionResult>) -> RetrievalReport {
    let in_scope: Vec<&QuestionResult> = results
        .iter()
        .filter(|r| r.category != "out-of-scope")
        .collect();
    let overall = mean(&in_scope);
    let mut categories = BTreeMap::new();
    for category in CATEGORIES.iter().filter(|c| **c != "out-of-scope") {
        let of: Vec<&QuestionResult> = in_scope
            .iter()
            .copied()
            .filter(|r| r.category == *category)
            .collect();
        if !of.is_empty() {
            categories.insert((*category).to_owned(), mean(&of));
        }
    }
    let mut groups = BTreeMap::new();
    for (key, value) in LANGS
        .iter()
        .map(|l| ("lang", *l))
        .chain(SPLITS.iter().map(|s| ("split", *s)))
    {
        let of: Vec<&QuestionResult> = in_scope
            .iter()
            .copied()
            .filter(|r| {
                if key == "lang" {
                    r.lang == value
                } else {
                    r.split == value
                }
            })
            .collect();
        if !of.is_empty() {
            groups.insert(format!("{key}:{value}"), mean(&of));
        }
    }
    RetrievalReport {
        in_scope: in_scope.len(),
        out_of_scope: results.len() - in_scope.len(),
        recall_at_5: overall.recall_at_5,
        recall_at_10: overall.recall_at_10,
        mrr: overall.mrr,
        categories,
        groups,
        results,
    }
}

/// Runs every question through search (top 10) and scores it.
pub async fn retrieval(pool: &PgPool, golden: &Golden) -> Result<RetrievalReport, sqlx::Error> {
    let mut results = Vec::with_capacity(golden.questions.len());
    for question in &golden.questions {
        let hits = index::search(pool, &question.question, None, 10).await?;
        results.push(score(question, &hits));
    }
    Ok(summarize(results))
}

impl RetrievalReport {
    pub fn markdown(&self) -> String {
        let mut out = String::from("# Retrieval evaluation\n\n");
        let _ = writeln!(
            out,
            "{} in-scope and {} out-of-scope questions.\n",
            self.in_scope, self.out_of_scope
        );
        out.push_str("| Category | Questions | Recall@5 | Recall@10 | MRR |\n");
        out.push_str("| --- | ---: | ---: | ---: | ---: |\n");
        for (name, score) in &self.categories {
            let _ = writeln!(
                out,
                "| {name} | {} | {:.3} | {:.3} | {:.3} |",
                score.questions, score.recall_at_5, score.recall_at_10, score.mrr
            );
        }
        let _ = writeln!(
            out,
            "| **all in-scope** | {} | **{:.3}** | **{:.3}** | **{:.3}** |\n",
            self.in_scope, self.recall_at_5, self.recall_at_10, self.mrr
        );
        if self.groups.len() > 2 {
            out.push_str("| Group | Questions | Recall@5 | Recall@10 | MRR |\n");
            out.push_str("| --- | ---: | ---: | ---: | ---: |\n");
            for (name, score) in &self.groups {
                let _ = writeln!(
                    out,
                    "| {name} | {} | {:.3} | {:.3} | {:.3} |",
                    score.questions, score.recall_at_5, score.recall_at_10, score.mrr
                );
            }
            out.push('\n');
        }
        let misses: Vec<&QuestionResult> = self
            .results
            .iter()
            .filter(|r| r.category != "out-of-scope" && r.recall_at_10 < 1.0)
            .collect();
        if !misses.is_empty() {
            out.push_str("## Questions with missing documents in the top 10\n\n");
            for miss in misses {
                let missing: Vec<&String> = miss
                    .expected
                    .iter()
                    .filter(|e| {
                        !e.split(" | ").any(|alternative| {
                            let doc = alternative.split('#').next().unwrap_or(alternative).trim();
                            miss.retrieved.iter().any(|c| {
                                c.starts_with(&format!("{doc}#"))
                                    || c.starts_with(&format!("{doc}@"))
                            })
                        })
                    })
                    .collect();
                let _ = writeln!(
                    out,
                    "- {} ({}): {} — missing {}",
                    miss.id,
                    miss.category,
                    miss.question,
                    missing
                        .iter()
                        .map(|m| format!("`{m}`"))
                        .collect::<Vec<_>>()
                        .join(", ")
                );
            }
            out.push('\n');
        }
        let out_of_scope: Vec<&QuestionResult> = self
            .results
            .iter()
            .filter(|r| r.category == "out-of-scope")
            .collect();
        if !out_of_scope.is_empty() {
            out.push_str("## Out-of-scope questions (top result, for the answer evaluation)\n\n");
            for result in out_of_scope {
                let _ = writeln!(
                    out,
                    "- {}: {} — {}",
                    result.id,
                    result.question,
                    result
                        .retrieved
                        .first()
                        .map_or("no results".to_owned(), |c| format!("`{c}`"))
                );
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hit(repo: &str, path: &str, anchor: &str) -> index::Hit {
        index::Hit {
            chunk_id: 0,
            repo: repo.into(),
            path: path.into(),
            title: String::new(),
            heading_path: vec![],
            anchor: anchor.into(),
            version: "v1".into(),
            citation: index::citation(repo, path, anchor, "v1"),
            content: String::new(),
            token_count: 0,
            score: 0.0,
            text_rank: None,
            identifier_rank: None,
        }
    }

    fn question(category: &str, expected: &[&str]) -> Question {
        Question {
            id: "q".into(),
            category: category.into(),
            question: "?".into(),
            expected: expected.iter().map(|e| (*e).to_owned()).collect(),
            facts: vec!["f".into()],
            forbidden: vec![],
            split: "tuning".into(),
            lang: "en".into(),
            evidence: None,
        }
    }

    #[test]
    fn expectations_match_documents_and_sections() {
        let h = hit("al", "docs/A.md", "refunds");
        assert!(matches("al/docs/A.md", &h));
        assert!(matches("al/docs/A.md#refunds", &h));
        assert!(!matches("al/docs/A.md#other", &h));
        assert!(!matches("al/docs/B.md", &h));
        assert!(!matches("alx/docs/A.md", &h));
        assert!(matches("al/docs/B.md | al/docs/A.md", &h));
        assert!(!matches("al/docs/B.md | al/docs/C.md", &h));
    }

    #[test]
    fn recall_and_rank_are_computed_per_question() {
        let q = question("multi-hop", &["a/x.md", "b/y.md"]);
        let mut hits: Vec<index::Hit> = (0..6).map(|i| hit("c", &format!("{i}.md"), "")).collect();
        hits.push(hit("a", "x.md", "s"));
        hits.push(hit("b", "y.md", ""));
        let result = score(&q, &hits);
        assert!((result.recall_at_5 - 0.0).abs() < 1e-9);
        assert!((result.recall_at_10 - 1.0).abs() < 1e-9);
        assert_eq!(result.first_relevant, Some(7));
    }

    #[test]
    fn the_summary_leaves_out_of_scope_questions_out_of_the_averages() {
        let a = score(
            &question("single-fact", &["a/x.md"]),
            &[hit("a", "x.md", "")],
        );
        let b = score(
            &question("single-fact", &["a/x.md"]),
            &[hit("a", "z.md", "")],
        );
        let c = score(&question("out-of-scope", &[]), &[hit("a", "x.md", "")]);
        let report = summarize(vec![a, b, c]);
        assert_eq!(report.in_scope, 2);
        assert_eq!(report.out_of_scope, 1);
        assert!((report.recall_at_10 - 0.5).abs() < 1e-9);
        assert!((report.mrr - 0.5).abs() < 1e-9);
        assert!(report.markdown().contains("missing `a/x.md`"));
    }

    #[test]
    fn the_golden_dataset_in_the_repository_is_valid() {
        let golden = Golden::load(Path::new("eval/golden.yaml")).unwrap();
        assert!(golden.questions.len() >= 40, "{}", golden.questions.len());
        for category in CATEGORIES {
            assert!(
                golden.questions.iter().any(|q| q.category == category),
                "no {category} question"
            );
        }
    }

    #[test]
    fn invalid_datasets_are_rejected() {
        let twice = "- {id: a, category: single-fact, question: q, expected: [r/p.md]}\n- {id: a, category: single-fact, question: q, expected: [r/p.md]}\n";
        assert!(Golden::parse(twice, "g").is_err());
        let unknown = "- {id: a, category: trivia, question: q, expected: [r/p.md]}\n";
        assert!(Golden::parse(unknown, "g").is_err());
        let empty = "- {id: a, category: single-fact, question: q}\n";
        assert!(Golden::parse(empty, "g").is_err());
        let oos = "- {id: a, category: out-of-scope, question: q, expected: [r/p.md]}\n";
        assert!(Golden::parse(oos, "g").is_err());
    }
}
