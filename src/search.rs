//! Keyless search over the knowledge base, for the MCP `search_docs` tool, `docs-rag search` and
//! the mock mode: no model, no index. Documents are ranked by BM25 over the query's terms (rare
//! terms count more, repeats saturate, long documents need more matches), with a bonus for terms
//! in the title or a heading. Each hit carries its best lines and the citation of the section they are in.

use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;

use serde::Serialize;

use crate::kb::{self, Kb};

/// Lines quoted per hit.
const LINES_PER_HIT: usize = 3;
/// Characters kept of a quoted line.
const LINE_CHARS: usize = 300;
/// BM25 term-frequency saturation and length normalization.
const K1: f64 = 1.2;
const B: f64 = 0.75;
/// A term in the title or a heading counts this much more.
const HEADING_BOOST: f64 = 1.5;

const STOPWORDS: [&str; 40] = [
    "the", "and", "for", "are", "how", "what", "which", "when", "where", "who", "why", "does",
    "can", "with", "from", "that", "this", "into", "your", "you", "its", "was", "will", "should",
    "there", "their", "them", "about", "have", "has", "not", "but", "use", "used", "using", "jak",
    "czy", "jaki", "jest", "gdzie",
];

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Line {
    /// 1-based line number.
    pub number: usize,
    pub text: String,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Hit {
    /// The section of the best line, or the document.
    pub citation: String,
    pub document: String,
    pub title: String,
    pub score: f64,
    pub lines: Vec<Line>,
}

/// The query's search terms: lowercase words and identifiers of three or more characters,
/// without common words. `EVENTS_TRANSPORT`, `order.cancelled` and `/api/v1/orders` stay whole.
pub fn terms(query: &str) -> Vec<String> {
    let mut seen = HashSet::new();
    query
        .split(|c: char| !(c.is_alphanumeric() || "_-./{}".contains(c)))
        .map(|t| t.trim_matches(|c: char| ".-/".contains(c)).to_lowercase())
        .filter(|t| t.chars().count() >= 3 && !STOPWORDS.contains(&t.as_str()))
        .filter(|t| seen.insert(t.clone()))
        .collect()
}

/// The heading anchor in force at each line of a Markdown text (`None` before the first one).
fn anchors_by_line(text: &str) -> Vec<Option<String>> {
    let mut current = None;
    let mut headings = kb::Headings::default();
    text.lines()
        .map(|line| {
            if let Some((_, anchor)) = headings.heading(line) {
                current = Some(anchor);
            }
            current.clone()
        })
        .collect()
}

fn clip(line: &str) -> String {
    let line = line.trim();
    if line.chars().count() <= LINE_CHARS {
        line.to_owned()
    } else {
        let mut clipped: String = line.chars().take(LINE_CHARS).collect();
        clipped.push('…');
        clipped
    }
}

/// The best `limit` documents for `query`, optionally in one repository.
pub fn search(kb: &Kb, query: &str, repo: Option<&str>, limit: usize) -> Vec<Hit> {
    let terms = terms(query);
    if terms.is_empty() || limit == 0 {
        return Vec::new();
    }
    let documents: Vec<_> = kb
        .documents()
        .filter(|(s, _)| repo.is_none_or(|r| r == s.repo))
        .map(|(s, d)| {
            let name = format!("{}/{}", s.repo, d.path);
            let text = kb.text(&name).unwrap_or_default();
            (s, d, name, text.to_lowercase())
        })
        .collect();
    // Document frequency over the whole knowledge base, so a repository filter does not change
    // what counts as rare.
    let all = kb.documents().count().max(1);
    let df: HashMap<&str, usize> = terms
        .iter()
        .map(|t| {
            let n = kb
                .documents()
                .filter(|(s, d)| {
                    kb.text(&format!("{}/{}", s.repo, d.path))
                        .is_some_and(|text| text.to_lowercase().contains(t.as_str()))
                })
                .count();
            (t.as_str(), n)
        })
        .collect();
    #[expect(clippy::cast_precision_loss, reason = "a few hundred documents")]
    let idf = |t: &str| ((all as f64 + 1.0) / (df[t] as f64 + 0.5)).ln();
    #[expect(clippy::cast_precision_loss, reason = "a few megabytes at most")]
    let average = kb.documents().map(|(_, d)| d.bytes as f64).sum::<f64>() / all as f64;
    let mut hits: Vec<Hit> = Vec::new();
    for (source, info, name, lower) in documents {
        // BM25: term frequency saturates, and long documents need more matches.
        #[expect(clippy::cast_precision_loss, reason = "a few megabytes at most")]
        let norm = K1 * (1.0 - B + B * lower.len() as f64 / average.max(1.0));
        let mut score = 0.0;
        for term in &terms {
            let count = lower.matches(term.as_str()).count();
            if count == 0 {
                continue;
            }
            #[expect(clippy::cast_precision_loss, reason = "small counts")]
            let tf = count as f64;
            let in_heading = info.title.to_lowercase().contains(term.as_str())
                || info
                    .sections
                    .iter()
                    .any(|s| s.heading.to_lowercase().contains(term.as_str()));
            score += idf(term) * (tf * (K1 + 1.0)) / (tf + norm)
                * if in_heading { HEADING_BOOST } else { 1.0 };
        }
        if score <= 0.0 {
            continue;
        }
        let original = kb.text(&name).unwrap_or_default();
        let anchors = anchors_by_line(original);
        let mut lines: Vec<(f64, usize, &str)> = original
            .lines()
            .enumerate()
            .filter_map(|(i, line)| {
                let lower = line.to_lowercase();
                let s: f64 = terms
                    .iter()
                    .filter(|t| lower.contains(t.as_str()))
                    .map(|t| idf(t))
                    .sum();
                (s > 0.0).then_some((s, i, line))
            })
            .collect();
        lines.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)));
        lines.truncate(LINES_PER_HIT);
        let anchor = lines
            .first()
            .and_then(|(_, i, _)| anchors.get(*i).cloned().flatten())
            .filter(|a| info.sections.iter().any(|s| &s.anchor == a));
        let mut quoted: Vec<Line> = lines
            .into_iter()
            .map(|(_, i, line)| Line {
                number: i + 1,
                text: clip(line),
            })
            .collect();
        quoted.sort_by_key(|l| l.number);
        hits.push(Hit {
            citation: kb::citation(&source.repo, &info.path, anchor.as_deref(), &source.version),
            document: name,
            title: info.title.clone(),
            score,
            lines: quoted,
        });
    }
    hits.sort_by(|a, b| {
        b.score
            .total_cmp(&a.score)
            .then(a.document.cmp(&b.document))
    });
    hits.truncate(limit);
    hits
}

/// Hits as text, for MCP tools and the mock mode.
pub fn render(hits: &[Hit]) -> String {
    if hits.is_empty() {
        return "No document matches.".to_owned();
    }
    let mut out = String::new();
    for hit in hits {
        let _ = writeln!(out, "--- {} · cite as [{}]", hit.title, hit.citation);
        for line in &hit.lines {
            let _ = writeln!(out, "{:>5}: {}", line.number, line.text);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn terms_keep_identifiers_and_drop_common_words() {
        assert_eq!(
            terms("What does EVENTS_TRANSPORT do for order.cancelled at /api/v1/orders?"),
            ["events_transport", "order.cancelled", "api/v1/orders"]
        );
        assert_eq!(terms("Jak działa BLIK?"), ["działa", "blik"]);
        assert_eq!(terms("is it ok"), Vec::<String>::new());
    }

    #[test]
    fn anchors_follow_headings_outside_code() {
        let text = "intro\n# Title\ntext\n```\n# code\n```\n## Next step\nmore";
        let anchors = anchors_by_line(text);
        assert_eq!(anchors[0], None);
        assert_eq!(anchors[2].as_deref(), Some("title"));
        assert_eq!(
            anchors[4].as_deref(),
            Some("title"),
            "fenced lines are code"
        );
        assert_eq!(anchors[7].as_deref(), Some("next-step"));
    }
}
