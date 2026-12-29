//! Short number formats used everywhere in the UI.

pub fn tokens(n: u64) -> String {
    let f = n as f64;
    match n {
        0..=999 => n.to_string(),
        1_000..=999_999 => trim(f / 1e3, "K"),
        1_000_000..=999_999_999 => trim(f / 1e6, "M"),
        _ => trim(f / 1e9, "B"),
    }
}

fn trim(v: f64, unit: &str) -> String {
    if v >= 100.0 {
        format!("{v:.0}{unit}")
    } else if v >= 10.0 {
        format!("{v:.1}{unit}")
    } else {
        format!("{v:.2}{unit}")
    }
}

pub fn cost(v: f64) -> String {
    if v <= 0.0 {
        "$0".to_string()
    } else if v < 0.01 {
        "<$0.01".to_string()
    } else if v < 1000.0 {
        format!("${v:.2}")
    } else {
        format!("${}", group(v.round() as u64))
    }
}

pub fn group(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::with_capacity(s.len() + s.len() / 3);
    for (i, ch) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

pub fn bytes(n: u64) -> String {
    let f = n as f64;
    if n < 1024 {
        format!("{n} B")
    } else if n < 1024 * 1024 {
        format!("{:.0} KB", f / 1024.0)
    } else if n < 1024 * 1024 * 1024 {
        format!("{:.1} MB", f / 1048576.0)
    } else {
        format!("{:.2} GB", f / 1073741824.0)
    }
}

pub fn plural(n: usize, one: &str, many: &str) -> String {
    format!("{} {}", group(n as u64), if n == 1 { one } else { many })
}

/// A readable model name: `claude-opus-5-5` → `Claude Opus 5.5`,
/// `gemini-3.8-flash-exp-a` → `Gemini 3.8 Flash Exp A`, `gpt-6.2-sol` →
/// `GPT-6.2 Sol`. Raw ids stay in exports and tooltips.
pub fn model(id: &str) -> String {
    let id = id.rsplit('/').next().unwrap_or(id);
    let parts: Vec<&str> = id
        .split(['-', '_', ' '])
        .filter(|p| !p.is_empty())
        .collect();
    let mut out: Vec<String> = Vec::new();
    let mut i = 0;
    while i < parts.len() {
        let p = parts[i];
        let num = |s: &str| !s.is_empty() && s.len() <= 2 && s.chars().all(|c| c.is_ascii_digit());
        // Claude-style versions are split by dashes: "4-6" means 4.6, but a
        // trailing 8-digit date stamp is dropped.
        if num(p) && i + 1 < parts.len() && num(parts[i + 1]) {
            out.push(format!("{}.{}", p, parts[i + 1]));
            i += 2;
            continue;
        }
        if p.len() == 8 && p.chars().all(|c| c.is_ascii_digit()) {
            i += 1;
            continue;
        }
        let word = match p.to_ascii_lowercase().as_str() {
            "gpt" | "glm" | "vl" | "xl" | "ai" => p.to_ascii_uppercase(),
            "deepseek" => "DeepSeek".to_string(),
            "opencode" => "OpenCode".to_string(),
            _ => {
                let mut c = p.chars();
                match c.next() {
                    Some(f) => f.to_uppercase().chain(c).collect(),
                    None => String::new(),
                }
            }
        };
        out.push(word);
        i += 1;
    }
    // "GPT 6.2" reads better joined, as OpenAI writes it.
    let mut s = out.join(" ");
    for brand in ["GPT ", "GLM "] {
        if s.starts_with(brand) && s[brand.len()..].starts_with(|c: char| c.is_ascii_digit()) {
            s.replace_range(brand.len() - 1..brand.len(), "-");
        }
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats() {
        assert_eq!(tokens(940), "940");
        assert_eq!(tokens(48_230_000), "48.2M");
        assert_eq!(tokens(1_234_000_000), "1.23B");
        assert_eq!(cost(182.4), "$182.40");
        assert_eq!(cost(12_345.6), "$12,346");
        assert_eq!(cost(0.004), "<$0.01");
        assert_eq!(bytes(1_500_000), "1.4 MB");
        assert_eq!(plural(1, "session", "sessions"), "1 session");
    }
}

#[cfg(test)]
mod model_tests {
    #[test]
    fn prettifies_model_ids() {
        assert_eq!(super::model("claude-opus-5-5"), "Claude Opus 5.5");
        assert_eq!(
            super::model("claude-opus-4-6-thinking"),
            "Claude Opus 4.6 Thinking"
        );
        assert_eq!(
            super::model("claude-3-5-sonnet-20241022"),
            "Claude 3.5 Sonnet"
        );
        assert_eq!(
            super::model("gemini-3.8-flash-exp-a"),
            "Gemini 3.8 Flash Exp A"
        );
        assert_eq!(super::model("gpt-6.2-sol"), "GPT-6.2 Sol");
        assert_eq!(
            super::model("deepseek-v4-flash-free"),
            "DeepSeek V4 Flash Free"
        );
        assert_eq!(super::model("glm-5.2"), "GLM-5.2");
        assert_eq!(super::model("openrouter/grok-4.5"), "Grok 4.5");
    }
}
