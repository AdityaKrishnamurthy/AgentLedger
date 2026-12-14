//! The data every scanner produces: one `Session` per chat, with its token
//! usage split into per-day, per-model buckets so any date range can be summed.

use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Provider {
    ClaudeCode,
    Codex,
    OpenCode,
    Freebuff,
    Antigravity,
    AntigravityCli,
    GeminiCli,
}

/// How many providers there are; per-provider arrays use this length.
pub const PROVIDERS: usize = 7;

impl Provider {
    pub const ALL: [Provider; PROVIDERS] = [
        Provider::ClaudeCode,
        Provider::Codex,
        Provider::OpenCode,
        Provider::Freebuff,
        Provider::Antigravity,
        Provider::AntigravityCli,
        Provider::GeminiCli,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Provider::ClaudeCode => "Claude Code",
            Provider::Codex => "Codex",
            Provider::OpenCode => "OpenCode",
            Provider::Freebuff => "Freebuff",
            Provider::Antigravity => "Antigravity",
            Provider::AntigravityCli => "Antigravity CLI",
            Provider::GeminiCli => "Gemini CLI",
        }
    }

    /// 0xAARRGGBB, tuned to read on the dark background.
    pub fn color(self) -> u32 {
        match self {
            Provider::ClaudeCode => 0xFFE08A5E,
            Provider::Codex => 0xFF3FBF94,
            Provider::OpenCode => 0xFFD9B44A,
            Provider::Freebuff => 0xFF7AD68C,
            Provider::Antigravity => 0xFFA987F0,
            Provider::AntigravityCli => 0xFF5E92F0,
            Provider::GeminiCli => 0xFF4CB8D6,
        }
    }

    pub fn index(self) -> usize {
        self as usize
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Usage {
    /// Fresh (uncached) input tokens.
    #[serde(default)]
    pub input: u64,
    /// Output tokens, reasoning included.
    #[serde(default)]
    pub output: u64,
    #[serde(default)]
    pub cache_read: u64,
    /// Cache writes billed at the short (5 minute) rate.
    #[serde(default)]
    pub cache_write: u64,
    /// Cache writes billed at the long (1 hour) rate.
    #[serde(default)]
    pub cache_write_1h: u64,
    /// The reasoning share of `output`, for display only.
    #[serde(default)]
    pub reasoning: u64,
}

impl Usage {
    pub fn total(&self) -> u64 {
        self.input + self.output + self.cache_read + self.cache_write + self.cache_write_1h
    }

    pub fn cache(&self) -> u64 {
        self.cache_read + self.cache_write + self.cache_write_1h
    }

    pub fn add(&mut self, o: &Usage) {
        self.input += o.input;
        self.output += o.output;
        self.cache_read += o.cache_read;
        self.cache_write += o.cache_write;
        self.cache_write_1h += o.cache_write_1h;
        self.reasoning += o.reasoning;
    }

    pub fn is_zero(&self) -> bool {
        self.total() == 0
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Bucket {
    /// Local calendar day, as days since 1970-01-01.
    pub day: i32,
    pub model: String,
    pub usage: Usage,
    /// Cost the tool itself recorded (OpenCode does); preferred when present.
    #[serde(default)]
    pub reported_cost: Option<f64>,
    /// Filled in after a scan from the price table; `None` means no price is known.
    #[serde(skip)]
    pub cost: Option<f64>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Session {
    pub provider: Provider,
    /// The app that drove the session: "Claude Code", "T3 Code", "Codex CLI", ...
    pub client: String,
    pub id: String,
    pub title: String,
    pub folder: String,
    /// Unix seconds.
    pub started: i64,
    pub updated: i64,
    pub bytes: u64,
    /// What deleting this session moves to the Recycle Bin. Empty when the
    /// session lives inside another app's database and must be deleted there.
    pub paths: Vec<PathBuf>,
    pub buckets: Vec<Bucket>,
    /// False when the tool keeps no readable token counts.
    pub tracks_tokens: bool,
    pub messages: u32,
    /// Set when the session also lives in an app's database, which has to be
    /// told about the delete as well as (or instead of) moving `paths`.
    #[serde(default)]
    pub db: Option<DbRef>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum DbRef {
    /// Rows in each listed `conversation_summaries.db`, keyed by conversation id.
    Antigravity { summaries: Vec<PathBuf> },
    /// Deleted through `opencode session delete <id>`, so OpenCode keeps its
    /// own tables consistent.
    OpenCode,
}

impl Session {
    pub fn deletable(&self) -> bool {
        !self.paths.is_empty() || self.db.is_some()
    }

    /// Written to in the last ten minutes: probably still open, so never deleted.
    pub fn is_live(&self, now: i64) -> bool {
        now - self.updated < 600
    }
}

/// Collapses the many spellings of one folder (`c:/x/`, `C:\x`) into one.
pub fn norm_folder(p: &str) -> String {
    #[cfg(target_os = "linux")]
    if p.trim().starts_with('/') {
        let path = p.trim().trim_end_matches('/');
        return if path.is_empty() {
            "/".into()
        } else {
            path.into()
        };
    }
    let mut s = p.trim().replace('/', "\\");
    if let Some(rest) = s.strip_prefix("\\\\?\\") {
        s = rest.to_string();
    }
    let b = s.as_bytes();
    if b.len() >= 2 && b[1] == b':' && b[0].is_ascii_lowercase() {
        s.replace_range(0..1, &(b[0] as char).to_ascii_uppercase().to_string());
    }
    while s.len() > 3 && s.ends_with('\\') {
        s.pop();
    }
    if s.is_empty() {
        "(no folder)".to_string()
    } else {
        s
    }
}

pub fn folder_key(p: &str) -> String {
    #[cfg(target_os = "linux")]
    if p.starts_with('/') {
        return p.into();
    }
    p.to_lowercase()
}

pub fn folder_name(p: &str) -> &str {
    #[cfg(target_os = "linux")]
    if p.starts_with('/') {
        return p.rsplit('/').find(|s| !s.is_empty()).unwrap_or(p);
    }
    p.rsplit('\\').find(|s| !s.is_empty()).unwrap_or(p)
}

/// Single-line, trimmed, at most `max` characters.
pub fn clean_title(s: &str, max: usize) -> String {
    let mut out = String::with_capacity(s.len().min(max * 4));
    let mut n = 0;
    let mut space = false;
    for ch in s.trim().chars() {
        if ch.is_whitespace() {
            space = true;
            continue;
        }
        if space && n > 0 {
            if n >= max {
                break;
            }
            out.push(' ');
            n += 1;
        }
        space = false;
        if n >= max {
            out.push('…');
            break;
        }
        out.push(ch);
        n += 1;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folders_normalise() {
        assert_eq!(norm_folder("c:/ADITYA K/Dev/x/"), "C:\\ADITYA K\\Dev\\x");
        assert_eq!(norm_folder("C:\\"), "C:\\");
        assert_eq!(norm_folder(""), "(no folder)");
        assert_eq!(folder_name("C:\\a\\b"), "b");
    }

    #[test]
    fn titles_collapse_and_cut() {
        assert_eq!(clean_title("  fix\n\n the   bug ", 50), "fix the bug");
        assert_eq!(clean_title("abcdef", 3), "abc…");
    }
}
