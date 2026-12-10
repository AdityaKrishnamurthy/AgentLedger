//! API list prices, used to estimate what the logged tokens would cost if
//! billed per token. Lookup order:
//!   1. `%LOCALAPPDATA%\AgentLedger\prices.json` (your own overrides)
//!   2. the built-in Anthropic table below
//!   3. LiteLLM's public price list, if T3 Code has cached a copy locally
//!   4. a small built-in table for common OpenAI / Google models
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
    ("claude-fable-5-1", 10.0, 50.0, 1.00),
    ("claude-mythos-5-1", 10.0, 50.0, 1.00),
    ("claude-fable-5", 10.0, 50.0, 1.00),
    ("claude-mythos-5", 10.0, 50.0, 1.00),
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

/// Fallbacks when no LiteLLM copy is on disk.
const OTHERS: &[(&str, f64, f64, f64)] = &[
    ("gpt-5-codex", 1.25, 10.0, 0.125),
    ("gpt-5-mini", 0.25, 2.0, 0.025),
    ("gpt-5-nano", 0.05, 0.40, 0.005),
    ("gpt-5", 1.25, 10.0, 0.125),
    ("gpt-4.1", 2.0, 8.0, 0.50),
    ("o4-mini", 1.10, 4.40, 0.275),
    ("o3", 2.0, 8.0, 0.50),
    ("gemini-2.5-pro", 1.25, 10.0, 0.31),
    ("gemini-2.5-flash-lite", 0.10, 0.40, 0.025),
    ("gemini-2.5-flash", 0.30, 2.50, 0.075),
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
    // Trailing -vN:N and -YYYYMMDD snapshot markers.
    for _ in 0..2 {
        if let Some(i) = m.rfind('-') {
            let tail = &m[i + 1..];
            if (tail.len() == 8 && tail.bytes().all(|b| b.is_ascii_digit())) || tail.starts_with("v1") {
                m.truncate(i);
            }
        }
    }
    m
}

fn longest_prefix<'a>(table: &'a [(&'a str, f64, f64, f64)], m: &str) -> Option<&'a (&'a str, f64, f64, f64)> {
    table
        .iter()
        .filter(|(k, ..)| m == *k || m.starts_with(&format!("{k}-")) || m.starts_with(&format!("{k}.")))
        .max_by_key(|(k, ..)| k.len())
}

impl Pricing {
    pub fn load(home: &Path, models: &BTreeSet<&str>) -> Pricing {
        let mut p = Pricing { sources: vec!["built-in"], ..Default::default() };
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
        let wanted: BTreeSet<String> = models.iter().map(|m| normalize(m)).collect();
        let lite_path = home.join(".t3").join("userdata").join("usage-model-rates.json");
        if let Ok(text) = std::fs::read_to_string(&lite_path) {
            if let Ok(doc) = serde_json::from_str::<LiteDoc>(&text) {
                for (key, e) in doc.document {
                    let (Some(i), Some(o)) = (e.input_cost_per_token, e.output_cost_per_token) else {
                        continue;
                    };
                    if key.contains('/') && !key.starts_with("openai/") && !key.starts_with("gemini/") {
                        continue;
                    }
                    let k = normalize(&key);
                    let hit = wanted.iter().any(|w| *w == k || w.starts_with(&format!("{k}-")));
                    if !hit || p.lite.contains_key(&k) && key.contains('/') {
                        continue;
                    }
                    p.lite.insert(
                        k,
                        Price {
                            input: i,
                            output: o,
                            cache_read: e.cache_read_input_token_cost.unwrap_or(i * 0.1),
                            cache_write: e.cache_creation_input_token_cost.unwrap_or(i * 1.25),
                            cache_write_1h: i * 2.0,
                        },
                    );
                }
                p.sources.push("LiteLLM (cached by T3 Code)");
            }
        }
        p
    }

    pub fn price(&self, model: &str) -> Option<Price> {
        let m = normalize(model);
        if let Some(p) = self.overrides.get(&m) {
            return Some(*p);
        }
        if m.starts_with("claude-") {
            if let Some((_, i, o, r)) = longest_prefix(CLAUDE, &m) {
                return Some(Price::mtok(*i, *o, *r));
            }
        }
        if let Some(p) = self.lite.get(&m) {
            return Some(*p);
        }
        if let Some((_, p)) = self
            .lite
            .iter()
            .filter(|(k, _)| k.len() >= 4 && m.starts_with(&format!("{k}-")))
            .max_by_key(|(k, _)| k.len())
        {
            return Some(*p);
        }
        longest_prefix(OTHERS, &m).map(|(_, i, o, r)| Price::mtok(*i, *o, *r))
    }

    pub fn cost(&self, model: &str, u: &Usage) -> Option<f64> {
        self.price(model).map(|p| p.cost(u))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_vendor_spellings() {
        assert_eq!(normalize("us.anthropic.claude-opus-5-5[1m]"), "claude-opus-5-5");
        assert_eq!(normalize("claude-opus-4-5-20251101"), "claude-opus-4-5");
        assert_eq!(normalize("openai/GPT-5"), "gpt-5");
        assert_eq!(normalize("anthropic.claude-opus-4-5-20251101-v1:0"), "claude-opus-4-5");
    }

    #[test]
    fn claude_prices_pick_the_most_specific_model() {
        let p = Pricing::default();
        let opus55 = p.price("claude-opus-5-5").unwrap();
        assert!((opus55.input * 1e6 - 4.0).abs() < 1e-9);
        let opus5 = p.price("claude-opus-5").unwrap();
        assert!((opus5.input * 1e6 - 5.0).abs() < 1e-9);
        let u = Usage { input: 1_000_000, output: 1_000_000, cache_read: 1_000_000, cache_write: 1_000_000, cache_write_1h: 1_000_000, reasoning: 0 };
        // 4 + 20 + 0.20 + 5 (1.25x) + 8 (2x)
        assert!((opus55.cost(&u) - 37.2).abs() < 1e-6);
        assert!(p.price("totally-unknown-model").is_none());
        assert!(p.price("gpt-5-codex-mini").is_some());
    }
}
