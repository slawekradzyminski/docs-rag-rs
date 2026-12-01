//! List prices of the models the evaluation uses, to turn token usage into dollars. Prices are
//! US dollars per million tokens, from Anthropic's published pricing on 2026-12-01; a cache write
//! (five-minute TTL) costs 1.25× the input price. An unknown model has no price, and the report
//! says so instead of guessing.

use super::Usage;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Price {
    pub input: f64,
    pub output: f64,
    pub cache_read: f64,
}

impl Price {
    pub fn cache_write(&self) -> f64 {
        self.input * 1.25
    }
}

/// The price of `model` for one request whose prompt is `prompt_tokens` long (Haiku 5.5 costs
/// more above 100K prompt tokens).
pub fn price(model: &str, prompt_tokens: u64) -> Option<Price> {
    let price = match model {
        "claude-sonnet-5-5" => Price {
            input: 2.0,
            output: 10.0,
            cache_read: 0.10,
        },
        "claude-opus-5-5" => Price {
            input: 4.0,
            output: 20.0,
            cache_read: 0.20,
        },
        "claude-haiku-5-5" if prompt_tokens <= 100_000 => Price {
            input: 0.10,
            output: 0.50,
            cache_read: 0.01,
        },
        "claude-haiku-5-5" => Price {
            input: 0.50,
            output: 2.50,
            cache_read: 0.05,
        },
        _ => return None,
    };
    Some(price)
}

#[expect(
    clippy::cast_precision_loss,
    reason = "token counts stay far below 2^52"
)]
fn millions(tokens: u64) -> f64 {
    tokens as f64 / 1_000_000.0
}

/// The cost of one response's usage, in dollars.
pub fn cost(model: &str, usage: &Usage) -> Option<f64> {
    let prompt =
        usage.input_tokens + usage.cache_read_input_tokens + usage.cache_creation_input_tokens;
    let price = price(model, prompt)?;
    Some(
        millions(usage.input_tokens) * price.input
            + millions(usage.output_tokens) * price.output
            + millions(usage.cache_read_input_tokens) * price.cache_read
            + millions(usage.cache_creation_input_tokens) * price.cache_write(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cost_counts_every_kind_of_token() {
        let usage = Usage {
            input_tokens: 1_000_000,
            output_tokens: 1_000_000,
            cache_creation_input_tokens: 1_000_000,
            cache_read_input_tokens: 1_000_000,
        };
        let total = cost("claude-sonnet-5-5", &usage).unwrap();
        assert!((total - (2.0 + 10.0 + 2.5 + 0.10)).abs() < 1e-9, "{total}");
    }

    #[test]
    fn haiku_costs_more_above_100k_prompt_tokens() {
        let small = Usage {
            input_tokens: 100_000,
            ..Usage::default()
        };
        let large = Usage {
            input_tokens: 100_001,
            ..Usage::default()
        };
        assert!((cost("claude-haiku-5-5", &small).unwrap() - 0.01).abs() < 1e-9);
        assert!(cost("claude-haiku-5-5", &large).unwrap() > 0.05);
    }

    #[test]
    fn unknown_models_have_no_price() {
        assert_eq!(cost("some-model", &Usage::default()), None);
    }
}
