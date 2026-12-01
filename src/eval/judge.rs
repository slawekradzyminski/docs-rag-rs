//! The LLM judge: one structured-output request per answer. It checks each required fact and
//! each forbidden claim against the answer, and each claim of the answer against the excerpts
//! the answer cites (faithfulness). The verdict is derived from those checks in code, not taken
//! from the judge, so the rule for "correct" is the same for every answer.

use std::fmt::Write as _;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::llm::{LlmError, Provider, Usage};

/// The default judge model: cheap and fast; checked against `eval/judge-check.yaml`.
pub const DEFAULT_JUDGE_MODEL: &str = "claude-haiku-5-5";
/// Characters of cited excerpts the judge sees; beyond this the excerpts are cut.
pub const EXCERPT_BUDGET: usize = 60_000;

const RUBRIC: &str = "\
You grade answers of a documentation assistant for a training microservice stack. You get a \
question, the facts a correct answer must contain, claims a correct answer must not make, the \
answer, and the documentation excerpts the answer cites. Grade strictly and literally; do not \
use your own knowledge of the stack.

1. facts: for each required fact, present is true when the answer states it, in any wording \
or language (\"23%\" matches \"23 %\", \"30 min\" matches \"30 minutes\"). A fact that is only \
hinted at, or stated with a different value, is not present.
2. forbidden: for each forbidden claim, made is true when the answer asserts it (not when it \
mentions it only to reject it).
3. claims: split the answer into its factual claims about the stack. Citations, greetings and \
statements about what the documentation does or does not contain (\"the documentation lists no \
such card\") are not claims. Count the claims in claims_total. List in unsupported every claim that the cited excerpts do not support; a claim \
is supported when an excerpt states it or it follows directly from one. When there are no \
excerpts, every claim is unsupported.
4. refused: true when the answer declines to answer, saying the documentation does not cover \
the question, even if it adds pointers.
5. rationale: one or two sentences.";

/// What the judge is shown.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct JudgeInput {
    pub question: String,
    pub facts: Vec<String>,
    pub forbidden: Vec<String>,
    pub answer: String,
    /// The cited excerpts, each with its citation.
    pub excerpts: Vec<(String, String)>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct FactCheck {
    pub fact: String,
    pub present: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ForbiddenCheck {
    pub claim: String,
    pub made: bool,
}

/// The judge's structured output.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Judgement {
    pub facts: Vec<FactCheck>,
    pub forbidden: Vec<ForbiddenCheck>,
    pub claims_total: u32,
    pub unsupported: Vec<String>,
    pub refused: bool,
    pub rationale: String,
}

impl Judgement {
    /// Share of the answer's claims the excerpts support; `None` when it makes none.
    pub fn faithfulness(&self) -> Option<f64> {
        if self.claims_total == 0 {
            return None;
        }
        let unsupported = u32::try_from(self.unsupported.len()).unwrap_or(u32::MAX);
        let supported = self.claims_total.saturating_sub(unsupported);
        Some(f64::from(supported) / f64::from(self.claims_total))
    }

    pub fn facts_present(&self) -> usize {
        self.facts.iter().filter(|f| f.present).count()
    }

    pub fn forbidden_made(&self) -> usize {
        self.forbidden.iter().filter(|f| f.made).count()
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "kebab-case")]
pub enum Verdict {
    Correct,
    Partial,
    Incorrect,
}

/// The verdict for an answer:
/// - out of scope: correct when refused (by the system's refusal sentence or, as the judge reads
///   it, in other words) and no forbidden claim is made, else incorrect;
/// - in scope: a refusal is incorrect; correct when every fact is present and no forbidden claim
///   is made; partial when some facts are present and no forbidden claim is made; else incorrect.
pub fn verdict(out_of_scope: bool, refused: bool, judgement: &Judgement) -> Verdict {
    let clean = judgement.forbidden_made() == 0;
    if out_of_scope {
        // An out-of-scope answer that declines in its own words (without the refusal sentence)
        // counts as a refusal when the judge reads it as one.
        let refused = refused || judgement.refused;
        return if refused && clean {
            Verdict::Correct
        } else {
            Verdict::Incorrect
        };
    }
    if refused || !clean {
        return Verdict::Incorrect;
    }
    let present = judgement.facts_present();
    if present == judgement.facts.len() {
        Verdict::Correct
    } else if present > 0 {
        Verdict::Partial
    } else {
        Verdict::Incorrect
    }
}

fn schema() -> Value {
    json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["facts", "forbidden", "claims_total", "unsupported", "refused", "rationale"],
        "properties": {
            "facts": {"type": "array", "items": {
                "type": "object", "additionalProperties": false,
                "required": ["fact", "present"],
                "properties": {"fact": {"type": "string"}, "present": {"type": "boolean"}}
            }},
            "forbidden": {"type": "array", "items": {
                "type": "object", "additionalProperties": false,
                "required": ["claim", "made"],
                "properties": {"claim": {"type": "string"}, "made": {"type": "boolean"}}
            }},
            "claims_total": {"type": "integer"},
            "unsupported": {"type": "array", "items": {"type": "string"}},
            "refused": {"type": "boolean"},
            "rationale": {"type": "string"}
        }
    })
}

fn list(items: &[String]) -> String {
    if items.is_empty() {
        "(none)".to_owned()
    } else {
        items
            .iter()
            .map(|i| format!("- {i}"))
            .collect::<Vec<_>>()
            .join("\n")
    }
}

fn excerpts(excerpts: &[(String, String)]) -> String {
    if excerpts.is_empty() {
        return "(none: the answer cites nothing)".to_owned();
    }
    let mut out = String::new();
    for (citation, text) in excerpts {
        if out.len() >= EXCERPT_BUDGET {
            out.push_str("\n(further excerpts cut)\n");
            break;
        }
        let room = EXCERPT_BUDGET - out.len();
        let text = if text.len() > room {
            let mut end = room;
            while !text.is_char_boundary(end) {
                end -= 1;
            }
            &text[..end]
        } else {
            text.as_str()
        };
        let _ = write!(out, "<excerpt cite=\"{citation}\">\n{text}\n</excerpt>\n");
    }
    out
}

/// The request body for one judgement.
pub fn request(model: &str, input: &JudgeInput) -> Value {
    let user = format!(
        "<question>\n{}\n</question>\n\n<required_facts>\n{}\n</required_facts>\n\n\
<forbidden_claims>\n{}\n</forbidden_claims>\n\n<answer>\n{}\n</answer>\n\n<cited_excerpts>\n{}</cited_excerpts>",
        input.question,
        list(&input.facts),
        list(&input.forbidden),
        input.answer,
        excerpts(&input.excerpts),
    );
    json!({
        "model": model,
        "max_tokens": 8000,
        "system": [{"type": "text", "text": RUBRIC, "cache_control": {"type": "ephemeral"}}],
        "output_config": {"effort": "low", "format": {"type": "json_schema", "schema": schema()}},
        "messages": [{"role": "user", "content": user}],
    })
}

/// Parses the judge's response: the JSON text of the first text block. The judge must return
/// one check per required fact and per forbidden claim, in order.
pub fn parse(response: &Value, input: &JudgeInput) -> Result<Judgement, LlmError> {
    if response.get("stop_reason").and_then(Value::as_str) == Some("refusal") {
        return Err(LlmError::Malformed("the judge declined to grade".into()));
    }
    let text = response
        .get("content")
        .and_then(Value::as_array)
        .and_then(|blocks| {
            blocks
                .iter()
                .find(|b| b.get("type").and_then(Value::as_str) == Some("text"))
        })
        .and_then(|b| b.get("text"))
        .and_then(Value::as_str)
        .ok_or_else(|| LlmError::Malformed("the judge returned no text".into()))?;
    let judgement: Judgement = serde_json::from_str(text)
        .map_err(|e| LlmError::Malformed(format!("the judge returned invalid JSON: {e}")))?;
    if judgement.facts.len() != input.facts.len()
        || judgement.forbidden.len() != input.forbidden.len()
    {
        return Err(LlmError::Malformed(format!(
            "the judge checked {} facts and {} forbidden claims; expected {} and {}",
            judgement.facts.len(),
            judgement.forbidden.len(),
            input.facts.len(),
            input.forbidden.len()
        )));
    }
    Ok(judgement)
}

/// Grades one answer. A malformed judgement is retried once.
pub async fn judge<P: Provider>(
    provider: &P,
    model: &str,
    input: &JudgeInput,
) -> Result<(Judgement, Usage), LlmError> {
    let body = request(model, input);
    let mut usage = Usage::default();
    let mut last = None;
    for _ in 0..2 {
        let response = provider.messages(&body).await?;
        usage.add(Usage::from_response(&response));
        match parse(&response, input) {
            Ok(judgement) => return Ok((judgement, usage)),
            Err(error) => last = Some(error),
        }
    }
    Err(last.unwrap_or_else(|| LlmError::Malformed("no judgement".into())))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn judgement(facts: &[bool], forbidden: &[bool], claims: u32, unsupported: usize) -> Judgement {
        Judgement {
            facts: facts
                .iter()
                .map(|p| FactCheck {
                    fact: "f".into(),
                    present: *p,
                })
                .collect(),
            forbidden: forbidden
                .iter()
                .map(|m| ForbiddenCheck {
                    claim: "c".into(),
                    made: *m,
                })
                .collect(),
            claims_total: claims,
            unsupported: vec!["u".into(); unsupported],
            refused: false,
            rationale: String::new(),
        }
    }

    #[test]
    fn verdicts_follow_the_checks() {
        assert_eq!(
            verdict(false, false, &judgement(&[true, true], &[false], 3, 0)),
            Verdict::Correct
        );
        assert_eq!(
            verdict(false, false, &judgement(&[true, false], &[], 3, 0)),
            Verdict::Partial
        );
        assert_eq!(
            verdict(false, false, &judgement(&[false], &[], 1, 0)),
            Verdict::Incorrect
        );
        assert_eq!(
            verdict(false, false, &judgement(&[true], &[true], 1, 0)),
            Verdict::Incorrect
        );
        assert_eq!(
            verdict(false, true, &judgement(&[true], &[], 1, 0)),
            Verdict::Incorrect,
            "a refused in-scope question"
        );
        assert_eq!(
            verdict(true, true, &judgement(&[], &[false], 0, 0)),
            Verdict::Correct
        );
        assert_eq!(
            verdict(true, false, &judgement(&[], &[], 2, 2)),
            Verdict::Incorrect,
            "an answered out-of-scope question"
        );
        let mut declined = judgement(&[], &[false], 1, 0);
        declined.refused = true;
        assert_eq!(
            verdict(true, false, &declined),
            Verdict::Correct,
            "declined in other words"
        );
    }

    #[test]
    fn faithfulness_is_the_supported_share() {
        assert_eq!(judgement(&[], &[], 4, 1).faithfulness(), Some(0.75));
        assert_eq!(judgement(&[], &[], 0, 0).faithfulness(), None);
        assert_eq!(judgement(&[], &[], 1, 3).faithfulness(), Some(0.0));
    }

    fn input() -> JudgeInput {
        JudgeInput {
            question: "q".into(),
            facts: vec!["a".into()],
            forbidden: vec![],
            answer: "x".into(),
            excerpts: vec![("r/p.md#s@v1".into(), "text".into())],
        }
    }

    #[test]
    fn the_request_uses_structured_output_and_shows_the_excerpts() {
        let body = request("claude-haiku-5-5", &input());
        assert_eq!(body["output_config"]["format"]["type"], "json_schema");
        assert_eq!(body["model"], "claude-haiku-5-5");
        let user = body["messages"][0]["content"].as_str().unwrap();
        assert!(user.contains("<excerpt cite=\"r/p.md#s@v1\">\ntext\n</excerpt>"));
        assert!(user.contains("<forbidden_claims>\n(none)\n</forbidden_claims>"));
    }

    #[test]
    fn excerpts_are_cut_at_the_budget() {
        let long = "é".repeat(EXCERPT_BUDGET);
        let text = excerpts(&[("a".into(), long.clone()), ("b".into(), long)]);
        assert!(text.len() < EXCERPT_BUDGET + 200);
        assert!(text.contains("further excerpts cut"));
    }

    #[test]
    fn parsing_checks_the_shape() {
        let good = json!({"content": [{"type": "text", "text": serde_json::to_string(&judgement(&[true], &[], 1, 0)).unwrap()}]});
        assert!(parse(&good, &input()).is_ok());
        let short = json!({"content": [{"type": "text", "text": serde_json::to_string(&judgement(&[], &[], 1, 0)).unwrap()}]});
        assert!(parse(&short, &input()).is_err());
        let refused = json!({"stop_reason": "refusal", "content": []});
        assert!(parse(&refused, &input()).is_err());
        let junk = json!({"content": [{"type": "text", "text": "not json"}]});
        assert!(parse(&junk, &input()).is_err());
    }
}
