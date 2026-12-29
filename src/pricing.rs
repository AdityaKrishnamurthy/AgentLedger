//! API list prices, used to estimate what the logged tokens would cost if
//! billed per token. Lookup order:
//!   1. `%LOCALAPPDATA%\AgentLedger\prices.json` (your own overrides)
//!   2. built-in standard API rates for known models
//!   3. exact models from LiteLLM's local T3 Code cache
//!
//! Nothing is fetched from the network.

use crate::model::Usage;
use serde::Deserialize;
use std::collections::{BTreeSet, HashMap};
use std::path::Path;

/// USD per token.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Price {
    pub input: f64,
    pub output: f64,
    pub cache_read: f64,
    pub cache_write: f64,
    pub cache_write_1h: f64,
}

impl Price {
    /// Per-million prices; cache writes follow Anthropic's 1.25x (5 min) and
    /// 2x (1 hour) multipliers unless set explicitly.
    const fn mtok(input: f64, output: f64, cache_read: f64) -> Price {
        Price {
            input: input / 1e6,
            output: output / 1e6,
            cache_read: cache_read / 1e6,
            cache_write: input * 1.25 / 1e6,
            cache_write_1h: input * 2.0 / 1e6,
        }
    }

    pub fn cost(&self, u: &Usage) -> f64 {
        u.input as f64 * self.input
            + u.output as f64 * self.output
            + u.cache_read as f64 * self.cache_read
            + u.cache_write as f64 * self.cache_write
            + u.cache_write_1h as f64 * self.cache_write_1h
    }
}

/// Anthropic first-party list prices (per million tokens: input, output, cache read).
const CLAUDE: &[(&str, f64, f64, f64)] = &[
    ("claude-fable-5-2", 8.0, 40.0, 0.20),
    ("claude-mythos-5-2", 8.0, 40.0, 0.20),
    ("claude-fable-5-1", 10.0, 50.0, 0.25),
    ("claude-mythos-5-1", 10.0, 50.0, 0.25),
    ("claude-fable-5", 10.0, 50.0, 1.00),
    ("claude-mythos-5", 10.0, 50.0, 1.00),
    ("claude-mythos-preview", 10.0, 50.0, 1.00),
    ("claude-opus-5-5", 4.0, 20.0, 0.20),
    ("claude-opus-5", 5.0, 25.0, 0.50),
    ("claude-opus-4-8", 5.0, 25.0, 0.50),
    ("claude-opus-4-7", 5.0, 25.0, 0.50),
    ("claude-opus-4-6", 5.0, 25.0, 0.50),
    ("claude-opus-4-5", 5.0, 25.0, 0.50),
    ("claude-opus-4-1", 15.0, 75.0, 1.50),
    ("claude-opus-4", 15.0, 75.0, 1.50),
    ("claude-sonnet-5-5", 2.0, 10.0, 0.10),
    ("claude-sonnet-5", 2.0, 10.0, 0.20),
    ("claude-sonnet-4-6", 3.0, 15.0, 0.30),
    ("claude-sonnet-4-5", 3.0, 15.0, 0.30),
    ("claude-sonnet-4", 3.0, 15.0, 0.30),
    ("claude-3-7-sonnet", 3.0, 15.0, 0.30),
    ("claude-3-5-sonnet", 3.0, 15.0, 0.30),
    ("claude-haiku-5-5", 0.10, 0.50, 0.01),
    ("claude-haiku-4-5", 1.0, 5.0, 0.10),
    ("claude-3-5-haiku", 0.80, 4.0, 0.08),
];

/// Standard text rates in USD per million tokens, including explicit cache writes.
type Rate = (&'static str, f64, f64, f64, f64, f64);
const OTHERS: &[Rate] = &[
    // https://developers.openai.com/api/docs/pricing
    ("gpt-6.3-astra", 8.0, 40.0, 0.40, 10.0, 20.0),
    ("gpt-6.2-astra", 8.0, 40.0, 0.40, 10.0, 20.0),
    ("gpt-6-astra", 10.0, 50.0, 1.00, 12.5, 25.0),
    ("gpt-6-cyber", 20.0, 100.0, 2.00, 25.0, 50.0),
    ("gpt-6.2-sol", 2.0, 10.0, 0.10, 2.5, 5.0),
    ("gpt-6.1-sol", 2.0, 10.0, 0.20, 2.5, 5.0),
    ("gpt-6-sol", 2.0, 10.0, 0.20, 2.5, 5.0),
    ("gpt-6.1-terra", 1.0, 5.0, 0.05, 1.25, 2.5),
    ("gpt-6-luna", 0.10, 0.50, 0.01, 0.125, 0.25),
    ("gpt-5.4-pro", 30.0, 180.0, 30.0, 0.0, 0.0),
    ("gpt-5.4-mini", 0.75, 4.50, 0.075, 0.0, 0.0),
    ("gpt-5.4-nano", 0.20, 1.25, 0.02, 0.0, 0.0),
    ("gpt-5.4", 2.50, 15.0, 0.25, 0.0, 0.0),
    ("gpt-5.3-codex", 1.75, 14.0, 0.175, 0.0, 0.0),
    ("gpt-5.3-chat-latest", 1.75, 14.0, 0.175, 0.0, 0.0),
    ("gpt-5.2-codex", 1.75, 14.0, 0.175, 0.0, 0.0),
    ("gpt-5-codex", 1.25, 10.0, 0.125, 0.0, 0.0),
    ("gpt-5-mini", 0.25, 2.0, 0.025, 0.0, 0.0),
    ("gpt-5-nano", 0.05, 0.40, 0.005, 0.0, 0.0),
    ("gpt-5", 1.25, 10.0, 0.125, 0.0, 0.0),
    ("gpt-4.1", 2.0, 8.0, 0.50, 0.0, 0.0),
    ("o4-mini", 1.10, 4.40, 0.275, 0.0, 0.0),
    ("o3", 2.0, 8.0, 0.50, 0.0, 0.0),
    // https://ai.google.dev/gemini-api/docs/pricing
    ("gemini-4-argon", 4.0, 20.0, 0.20, 0.0, 0.0),
    ("gemini-4-carbon", 4.0, 20.0, 0.20, 0.0, 0.0),
    ("gemini-4-neon", 3.0, 15.0, 0.15, 0.0, 0.0),
    ("gemini-4-hydrogen", 1.5, 7.5, 0.075, 0.0, 0.0),
    ("gemini-4-helium", 1.5, 7.5, 0.075, 0.0, 0.0),
    ("gemini-3.8-flash-cyber", 1.5, 7.5, 0.15, 0.0, 0.0),
    ("gemini-3.8-flash", 1.5, 7.5, 0.15, 0.0, 0.0),
    ("gemini-3.7-flash", 0.75, 3.75, 0.075, 0.0, 0.0),
    ("gemini-3.6-flash", 0.75, 3.75, 0.075, 0.0, 0.0),
    ("gemini-3.5-flash-lite", 0.30, 2.50, 0.03, 0.0, 0.0),
    ("gemini-3.5-flash", 1.50, 9.0, 0.15, 0.0, 0.0),
    ("gemini-3.1-pro-preview", 2.0, 12.0, 0.20, 0.0, 0.0),
    ("gemini-3.1-pro", 2.0, 12.0, 0.20, 0.0, 0.0),
    ("gemini-3.1-flash-lite-preview", 0.25, 1.50, 0.025, 0.0, 0.0),
    ("gemini-3.1-flash-lite", 0.25, 1.50, 0.025, 0.0, 0.0),
    ("gemini-3-flash-preview", 0.50, 3.0, 0.05, 0.0, 0.0),
    ("gemini-3-flash", 0.50, 3.0, 0.05, 0.0, 0.0),
    ("gemini-2.5-pro", 1.25, 10.0, 0.31, 0.0, 0.0),
    ("gemini-2.5-flash-lite", 0.10, 0.40, 0.025, 0.0, 0.0),
    ("gemini-2.5-flash", 0.30, 2.50, 0.075, 0.0, 0.0),
    // DeepSeek / ZAI GLM / xAI Grok fallbacks when a tool omits reported cost
    ("deepseek-v4-pro", 1.32, 3.96, 0.044, 0.0, 0.0),
    ("deepseek-v4-flash", 0.30, 1.20, 0.006, 0.0, 0.0),
    ("glm-5.4", 1.40, 4.40, 0.26, 1.75, 1.75),
    ("glm-5.3", 1.68, 5.28, 0.312, 2.10, 2.10),
    ("glm-5.2", 1.40, 4.40, 0.26, 0.0, 0.0),
    ("glm-5", 1.00, 3.20, 0.10, 0.0, 0.0),
    ("grok-4.7", 2.0, 6.0, 0.50, 0.0, 0.0),
    ("grok-4.6", 2.0, 6.0, 0.50, 0.0, 0.0),
    ("grok-4.5", 2.0, 6.0, 0.50, 0.0, 0.0),
];

#[derive(Deserialize)]
struct LiteDoc {
    document: HashMap<String, LiteEntry>,
}

#[derive(Deserialize)]
struct LiteEntry {
    input_cost_per_token: Option<f64>,
    output_cost_per_token: Option<f64>,
    cache_read_input_token_cost: Option<f64>,
    cache_creation_input_token_cost: Option<f64>,
}

#[derive(Deserialize)]
struct Override {
    input: f64,
    output: f64,
    #[serde(default)]
    cache_read: Option<f64>,
    #[serde(default)]
    cache_write: Option<f64>,
}

#[derive(Default)]
pub struct Pricing {
    overrides: HashMap<String, Price>,
    lite: HashMap<String, Price>,
    pub sources: Vec<&'static str>,
}

/// `us.anthropic.claude-opus-5-5[1m]` → `claude-opus-5-5`,
/// `openai/gpt-5` → `gpt-5`, `claude-opus-4-5-20251101` → `claude-opus-4-5`.
pub fn normalize(model: &str) -> String {
    let mut m = model.trim().to_ascii_lowercase();
    if let Some(i) = m.find('[') {
        m.truncate(i);
    }
    if let Some(i) = m.rfind('/') {
        m = m[i + 1..].to_string();
    }
    if let Some(i) = m.find("claude-") {
        m = m[i..].to_string();
    }
    if let Some(i) = m.find('@') {
        m.truncate(i);
    }
    // OpenAI dashed snapshot dates and Anthropic compact snapshot dates.
    if m.len() >= 11 {
        let split = m.len() - 11;
        if let Some(date) = m.get(split..).and_then(|tail| tail.strip_prefix('-')) {
            if crate::time::parse_ymd(date).is_some() {
                m.truncate(split);
            }
        }
    }
    // Trailing -vN:N and -YYYYMMDD snapshot markers.
    for _ in 0..2 {
        if let Some(i) = m.rfind('-') {
            let tail = &m[i + 1..];
            if (tail.len() == 8 && tail.bytes().all(|b| b.is_ascii_digit()))
                || tail.starts_with("v1")
            {
                m.truncate(i);
            }
        }
    }
    m
}

/// Strips known effort/tier/channel suffixes added by wrappers (e.g. Antigravity
/// `-h`, `-n`, `-tiered-high`, `-exp-a`, `-medium`, `-thinking`) to find the
/// canonical base model for rate lookup without blind prefix matching.
fn canonical_base(m: &str) -> &str {
    if m.starts_with("claude-") {
        for suffix in ["-thinking", "-xhigh", "-high", "-medium", "-low"] {
            if let Some(base) = m.strip_suffix(suffix) {
                return base;
            }
        }
    } else if m.starts_with("gemini-") {
        for suffix in [
            "-tiered-xhigh",
            "-tiered-high",
            "-tiered-medium",
            "-tiered-low",
            "-tiered",
            "-xhigh",
            "-high",
            "-medium",
            "-low",
            "-exp-a",
            "-exp-b",
            "-exp-c",
            "-eap",
            "-h",
            "-m",
            "-l",
            "-n",
        ] {
            if let Some(base) = m.strip_suffix(suffix) {
                return base;
            }
        }
    }
    m
}

impl Pricing {
    pub fn load(home: &Path, models: &BTreeSet<&str>) -> Pricing {
        let mut p = Pricing {
            sources: vec!["built-in"],
            ..Default::default()
        };
        if let Some(map) = crate::store::read_json::<HashMap<String, Override>>("prices.json") {
            for (k, o) in map {
                let mut pr = Price::mtok(o.input, o.output, o.cache_read.unwrap_or(o.input * 0.1));
                if let Some(w) = o.cache_write {
                    pr.cache_write = w / 1e6;
                }
                p.overrides.insert(normalize(&k), pr);
            }
            p.sources.push("prices.json");
        }
        // Only keep LiteLLM entries for models that actually appear, so the
        // multi-thousand-entry list never stays in memory.
        let mut wanted: BTreeSet<String> = BTreeSet::new();
        for m in models {
            let n = normalize(m);
            let b = canonical_base(&n).to_string();
            wanted.insert(n);
            wanted.insert(b);
        }
        let lite_path = home
            .join(".t3")
            .join("userdata")
            .join("usage-model-rates.json");
        if let Ok(text) = std::fs::read_to_string(&lite_path) {
            if let Ok(doc) = serde_json::from_str::<LiteDoc>(&text) {
                for (key, e) in doc.document {
                    let (Some(i), Some(o)) = (e.input_cost_per_token, e.output_cost_per_token)
                    else {
                        continue;
                    };
                    if key.contains('/')
                        && !key.starts_with("openai/")
                        && !key.starts_with("gemini/")
                        && !key.starts_with("anthropic/")
                    {
                        continue;
                    }
                    let k = normalize(&key);
                    let hit = wanted.contains(&k);
                    if !hit || p.lite.contains_key(&k) && key.contains('/') {
                        continue;
                    }
                    p.lite.insert(
                        k,
                        Price {
                            input: i,
                            output: o,
                            cache_read: e.cache_read_input_token_cost.unwrap_or(i),
                            cache_write: e.cache_creation_input_token_cost.unwrap_or(0.0),
                            cache_write_1h: e.cache_creation_input_token_cost.unwrap_or(0.0),
                        },
                    );
                }
                p.sources.push("LiteLLM via T3");
            }
        }
        p
    }

    pub fn price(&self, model: &str) -> Option<Price> {
        let m = normalize(model);
        let base = canonical_base(&m);
        if let Some(p) = self.overrides.get(&m).or_else(|| self.overrides.get(base)) {
            return Some(*p);
        }
        if m.ends_with("-free") {
            return Some(Price {
                input: 0.0,
                output: 0.0,
                cache_read: 0.0,
                cache_write: 0.0,
                cache_write_1h: 0.0,
            });
        }
        if let Some((_, input, output, read)) = CLAUDE
            .iter()
            .find(|(key, ..)| *key == m)
            .or_else(|| CLAUDE.iter().find(|(key, ..)| *key == base))
        {
            return Some(Price::mtok(*input, *output, *read));
        }
        if let Some((_, input, output, read, write, long_write)) = OTHERS
            .iter()
            .find(|(key, ..)| *key == m)
            .or_else(|| OTHERS.iter().find(|(key, ..)| *key == base))
        {
            return Some(Price {
                input: input / 1e6,
                output: output / 1e6,
                cache_read: read / 1e6,
                cache_write: write / 1e6,
                cache_write_1h: long_write / 1e6,
            });
        }
        self.lite.get(&m).or_else(|| self.lite.get(base)).copied()
    }

    pub fn cost(&self, model: &str, day: i32, u: &Usage) -> Option<f64> {
        let normalized = normalize(model);
        let base = canonical_base(&normalized);
        let price = self.price(model)?;
        if base == "gemini-3.8-flash"
            && !self.overrides.contains_key(&normalized)
            && !self.overrides.contains_key(base)
            && day < crate::time::parse_ymd("2027-01-01").unwrap()
        {
            // The introductory pricing applied through December 2026.
            return Some(price.cost(u) / 2.0);
        }
        Some(price.cost(u))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_vendor_spellings() {
        assert_eq!(
            normalize("us.anthropic.claude-opus-5-5[1m]"),
            "claude-opus-5-5"
        );
        assert_eq!(normalize("claude-opus-4-5-20251101"), "claude-opus-4-5");
        assert_eq!(normalize("openai/GPT-5"), "gpt-5");
        assert_eq!(
            normalize("anthropic.claude-opus-4-5-20251101-v1:0"),
            "claude-opus-4-5"
        );
    }

    #[test]
    fn uses_standard_rates_and_applies_the_flash_introductory_price_by_day() {
        let p = Pricing::default();
        let tokens = Usage {
            input: 1_000_000,
            output: 1_000_000,
            cache_read: 1_000_000,
            cache_write: 1_000_000,
            ..Default::default()
        };
        let december = crate::time::parse_ymd("2026-12-23").unwrap();
        let january = crate::time::parse_ymd("2027-01-01").unwrap();
        assert!((p.cost("gpt-6.2-sol", december, &tokens).unwrap() - 14.6).abs() < 1e-9);
        assert!((p.cost("gemini-3.8-flash", december, &tokens).unwrap() - 4.575).abs() < 1e-9);
        assert!((p.cost("gemini-3.8-flash", january, &tokens).unwrap() - 9.15).abs() < 1e-9);
    }

    #[test]
    fn claude_prices_pick_the_most_specific_model() {
        let p = Pricing::default();
        let opus55 = p.price("claude-opus-5-5").unwrap();
        assert!((opus55.input * 1e6 - 4.0).abs() < 1e-9);
        let opus5 = p.price("claude-opus-5").unwrap();
        assert!((opus5.input * 1e6 - 5.0).abs() < 1e-9);
        let u = Usage {
            input: 1_000_000,
            output: 1_000_000,
            cache_read: 1_000_000,
            cache_write: 1_000_000,
            cache_write_1h: 1_000_000,
            reasoning: 0,
        };
        // 4 + 20 + 0.20 + 5 (1.25x) + 8 (2x)
        assert!((opus55.cost(&u) - 37.2).abs() < 1e-6);
        assert!(p.price("totally-unknown-model").is_none());
        assert!(p.price("gpt-5-codex-mini").is_none());
        assert!(p.price("gpt-5.99-unknown").is_none());
        assert!(p.price("gemini-3.8-flash-experimental").is_none());
        assert_eq!(normalize("gpt-5.4-2026-03-05"), "gpt-5.4");
    }

    #[test]
    fn recognizes_effort_tier_and_channel_variants_and_free_models() {
        let p = Pricing::default();
        let dec = crate::time::parse_ymd("2026-12-26").unwrap();
        let one_m = Usage {
            input: 1_000_000,
            ..Default::default()
        };
        assert!((p.cost("gemini-3.8-flash-n", dec, &one_m).unwrap() - 0.75).abs() < 1e-9);
        assert!((p.cost("gemini-3.8-flash-exp-a", dec, &one_m).unwrap() - 0.75).abs() < 1e-9);
        assert!((p.cost("gemini-3.7-flash-exp-b", dec, &one_m).unwrap() - 0.75).abs() < 1e-9);
        assert!((p.cost("gemini-4-helium", dec, &one_m).unwrap() - 1.50).abs() < 1e-9);
        assert!((p.cost("gemini-4-neon-h", dec, &one_m).unwrap() - 3.00).abs() < 1e-9);
        assert!(
            (p.cost("gemini-4-hydrogen-tiered-high", dec, &one_m)
                .unwrap()
                - 1.50)
                .abs()
                < 1e-9
        );
        assert!((p.cost("claude-opus-5-5-medium", dec, &one_m).unwrap() - 4.00).abs() < 1e-9);
        assert!((p.cost("deepseek-v4.1-flash-free", dec, &one_m).unwrap() - 0.0).abs() < 1e-9);
    }
}
