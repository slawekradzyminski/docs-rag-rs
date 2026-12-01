//! An answer and its checks: the citations it makes, which of them hold, the refusal rule, and
//! the keyless mock answer.
//!
//! A citation holds when it names a document of the knowledge base at its version (and, for
//! `#anchor`, one of its sections), and the harness actually read or found that document. The
//! others are removed from the text; an answer with no citation left becomes a refusal that
//! names the repositories searched.

use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::sync::LazyLock;

use regex::Regex;
use serde::Serialize;

use crate::config::Mode;
use crate::kb::{self, Kb};
use crate::llm::Usage;
use crate::search;

/// What a model says when the documentation does not cover a question.
pub const REFUSAL: &str = "The documentation does not cover this question.";

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct CitationCheck {
    pub citation: String,
    pub verified: bool,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct ToolCall {
    /// 1-based turn of the harness in which it was called.
    pub turn: u32,
    pub name: String,
    pub input: serde_json::Value,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Answer {
    pub answer: String,
    pub refused: bool,
    pub mode: Mode,
    pub model: Option<String>,
    pub citations: Vec<CitationCheck>,
    /// Citations removed from the answer because they did not hold.
    pub dropped_citations: Vec<String>,
    /// `repo/path` of every document the harness read or found (mock: the hits).
    pub consulted: Vec<String>,
    pub tool_calls: Vec<ToolCall>,
    /// Repositories the answer was looked for in.
    pub searched_sources: Vec<String>,
    pub usage: Usage,
    pub turns: u32,
    /// What the harness reported the answer cost.
    pub cost_usd: Option<f64>,
    /// The model's own text before citation checking and refusal (absent in mock mode).
    pub draft: Option<String>,
    pub trace_id: String,
}

pub fn new_trace_id() -> String {
    uuid::Uuid::new_v4().simple().to_string()
}

static BRACKETS: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\[([^\[\]\n]+)\]").expect("valid pattern"));
static CITATION: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^[A-Za-z0-9._-]+/[^\s@\[\]]+@[A-Za-z0-9._-]+$").expect("valid pattern")
});

/// The citations an answer makes, in order of first appearance.
pub fn citations_in(text: &str) -> Vec<String> {
    let mut found: Vec<String> = Vec::new();
    for bracket in BRACKETS.captures_iter(text) {
        for part in bracket[1].split([',', ';']) {
            let part = part.trim().trim_matches('`');
            if CITATION.is_match(part) && !found.iter().any(|f| f == part) {
                found.push(part.to_owned());
            }
        }
    }
    found
}

/// Does `citation` hold: a document (and section) of `kb` at its version, consulted?
pub fn verified(kb: &Kb, consulted: &BTreeSet<String>, citation: &str) -> bool {
    kb.resolves(citation)
        && kb::parse_citation(citation).is_some_and(|(document, _, _)| consulted.contains(document))
}

/// Removes the citations in `drop` from bracketed citation lists; empty brackets disappear.
fn remove_citations(text: &str, drop: &[String]) -> String {
    let replaced = BRACKETS.replace_all(text, |caps: &regex::Captures<'_>| {
        let parts: Vec<&str> = caps[1]
            .split([',', ';'])
            .map(|p| p.trim().trim_matches('`'))
            .collect();
        if !parts.iter().all(|p| CITATION.is_match(p)) {
            return caps[0].to_owned();
        }
        let kept: Vec<&str> = parts
            .into_iter()
            .filter(|p| !drop.iter().any(|d| d == p))
            .collect();
        if kept.is_empty() {
            String::new()
        } else {
            format!("[{}]", kept.join(", "))
        }
    });
    // Dropping a citation can leave a space before punctuation.
    replaced
        .replace(" .", ".")
        .replace(" ,", ",")
        .trim()
        .to_owned()
}

/// Checks the draft's citations with `holds`; unverified ones are removed when `enforce`.
pub fn check(
    draft: &str,
    holds: impl Fn(&str) -> bool,
    enforce: bool,
) -> (String, Vec<CitationCheck>, Vec<String>) {
    let checks: Vec<CitationCheck> = citations_in(draft)
        .into_iter()
        .map(|citation| CitationCheck {
            verified: holds(&citation),
            citation,
        })
        .collect();
    let unverified: Vec<String> = checks
        .iter()
        .filter(|c| !c.verified)
        .map(|c| c.citation.clone())
        .collect();
    if enforce && !unverified.is_empty() {
        (remove_citations(draft, &unverified), checks, unverified)
    } else {
        (draft.trim().to_owned(), checks, Vec::new())
    }
}

pub fn refusal(searched: &[String]) -> String {
    if searched.is_empty() {
        REFUSAL.to_owned()
    } else {
        format!("{REFUSAL} Searched: {}.", searched.join(", "))
    }
}

/// What the harness produced, before checking.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Draft {
    pub text: String,
    pub consulted: BTreeSet<String>,
    pub tool_calls: Vec<ToolCall>,
    pub usage: Usage,
    pub turns: u32,
    pub cost_usd: Option<f64>,
    pub model: Option<String>,
}

/// Checks a draft's citations and applies the refusal rule.
pub fn finish(kb: &Kb, draft: Draft, enforce: bool, trace_id: String) -> Answer {
    let searched: Vec<String> = kb.sources().iter().map(|s| s.repo.clone()).collect();
    let (text, citations, dropped) =
        check(&draft.text, |c| verified(kb, &draft.consulted, c), enforce);
    let backed = citations.iter().any(|c| c.verified || !enforce);
    // A refusal may point to what the documentation does cover, with citations; it stays a
    // refusal, and its text is kept.
    let says_not_covered = draft.text.trim_start().starts_with(REFUSAL);
    let refused = !backed || says_not_covered;
    Answer {
        answer: if backed { text } else { refusal(&searched) },
        refused,
        mode: Mode::Llm,
        model: draft.model,
        citations,
        dropped_citations: dropped,
        consulted: draft.consulted.into_iter().collect(),
        tool_calls: draft.tool_calls,
        searched_sources: searched,
        usage: draft.usage,
        turns: draft.turns,
        cost_usd: draft.cost_usd,
        draft: Some(draft.text),
        trace_id,
    }
}

/// Keyless: the best matching lines of the best documents, quoted with their citations.
pub fn mock(kb: &Kb, question: &str, limit: usize) -> Answer {
    let hits = search::search(kb, question, None, limit);
    let searched: Vec<String> = kb.sources().iter().map(|s| s.repo.clone()).collect();
    let answer = if hits.is_empty() {
        refusal(&searched)
    } else {
        let mut out = String::from("Mock mode (no model): the best matching documentation.\n");
        for hit in &hits {
            let _ = writeln!(out, "\n[{}] {}", hit.citation, hit.title);
            for line in &hit.lines {
                let _ = writeln!(out, "> {}", line.text);
            }
        }
        out
    };
    Answer {
        refused: hits.is_empty(),
        answer,
        mode: Mode::Mock,
        model: None,
        citations: hits
            .iter()
            .map(|h| CitationCheck {
                citation: h.citation.clone(),
                verified: true,
            })
            .collect(),
        dropped_citations: Vec::new(),
        consulted: hits.iter().map(|h| h.document.clone()).collect(),
        tool_calls: Vec::new(),
        searched_sources: searched,
        usage: Usage::default(),
        turns: 0,
        cost_usd: None,
        draft: None,
        trace_id: new_trace_id(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn citations_are_found_alone_and_in_lists() {
        let text = "Use 4000 0000 0000 3220 [pay/README.md#test-cards@v1.1.0]. \
                    Refunds use the feed [al/docs/A.md#refunds@abc1234, `al/docs/B.md@abc1234`]; \
                    see [this link](https://x) and [pay/README.md#test-cards@v1.1.0] again.";
        assert_eq!(
            citations_in(text),
            [
                "pay/README.md#test-cards@v1.1.0",
                "al/docs/A.md#refunds@abc1234",
                "al/docs/B.md@abc1234"
            ]
        );
    }

    #[test]
    fn unverified_citations_are_dropped_from_the_text() {
        let holds = |c: &str| c == "a/x.md#s@v1";
        let draft = "Fact one [a/x.md#s@v1, b/y.md#t@v1]. Fact two [b/y.md#t@v1]. Link [docs](u).";
        let (text, checks, dropped) = check(draft, holds, true);
        assert_eq!(text, "Fact one [a/x.md#s@v1]. Fact two. Link [docs](u).");
        assert_eq!(dropped, ["b/y.md#t@v1"]);
        assert_eq!(checks.len(), 2);
        assert!(checks[0].verified && !checks[1].verified);
        let (text, _, dropped) = check(draft, holds, false);
        assert_eq!(text, draft);
        assert_eq!(dropped, Vec::<String>::new());
    }

    #[test]
    fn refusals_name_the_searched_sources() {
        assert_eq!(
            refusal(&["a".into(), "b".into()]),
            "The documentation does not cover this question. Searched: a, b."
        );
        assert_eq!(refusal(&[]), REFUSAL);
    }
}
