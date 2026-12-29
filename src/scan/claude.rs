//! Claude Code: `~/.claude/projects/<project>/<session>.jsonl`, with subagent
//! logs in `<session>/subagents/`. Also covers wrappers that drive Claude Code
//! (T3 Code, the VS Code extension, the Agent SDK) via the `entrypoint` field.

use super::{dir_size, file_size, for_each_line, stamp_of, walk, Job, Kind};
use crate::model::{clean_title, norm_folder, Bucket, Provider, Session, Usage};
use crate::time::{local_day, parse_iso};
use serde::Deserialize;
use serde_json::value::RawValue;
use std::borrow::Cow;
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

pub fn jobs(home: &Path, out: &mut Vec<Job>) {
    let config = home.join(".claude");
    let config = super::source("claude_home")
        .unwrap_or_else(|| super::agent_home("CLAUDE_CONFIG_DIR", config));
    let Ok(projects) = fs::read_dir(config.join("projects")) else {
        return;
    };
    for proj in projects.flatten() {
        let Ok(rd) = fs::read_dir(proj.path()) else {
            continue;
        };
        for e in rd.flatten() {
            let p = e.path();
            if p.extension().is_some_and(|x| x == "jsonl") && p.is_file() {
                let mut files = vec![p.clone()];
                walk(&p.with_extension(""), ".jsonl", &mut files);
                let stamp = stamp_of(&files);
                out.push(Job {
                    key: p,
                    files,
                    stamp,
                    kind: Kind::Claude,
                });
            }
        }
    }
}

#[derive(Deserialize)]
struct Line<'a> {
    #[serde(rename = "type", borrow)]
    t: Option<Cow<'a, str>>,
    #[serde(borrow)]
    timestamp: Option<Cow<'a, str>>,
    #[serde(borrow)]
    cwd: Option<Cow<'a, str>>,
    #[serde(borrow)]
    entrypoint: Option<Cow<'a, str>>,
    #[serde(rename = "isSidechain")]
    sidechain: Option<bool>,
    #[serde(rename = "isMeta")]
    meta: Option<bool>,
    #[serde(borrow)]
    message: Option<Msg<'a>>,
    #[serde(rename = "requestId", borrow)]
    request_id: Option<Cow<'a, str>>,
    #[serde(rename = "customTitle")]
    custom_title: Option<String>,
    #[serde(rename = "aiTitle")]
    ai_title: Option<String>,
    summary: Option<String>,
}

#[derive(Deserialize)]
struct Msg<'a> {
    #[serde(borrow)]
    id: Option<Cow<'a, str>>,
    #[serde(borrow)]
    model: Option<Cow<'a, str>>,
    usage: Option<CUsage>,
    #[serde(borrow)]
    content: Option<&'a RawValue>,
}

#[derive(Deserialize, Default)]
struct CUsage {
    #[serde(default)]
    input_tokens: u64,
    #[serde(default)]
    output_tokens: u64,
    #[serde(default)]
    cache_creation_input_tokens: u64,
    #[serde(default)]
    cache_read_input_tokens: u64,
    cache_creation: Option<CacheCreation>,
    output_tokens_details: Option<OutDetails>,
    /// Advisor calls made inside the turn, billed on their own model.
    #[serde(default)]
    iterations: Vec<Iteration>,
}

#[derive(Deserialize, Default)]
struct Iteration {
    #[serde(rename = "type", default)]
    kind: String,
    #[serde(default)]
    model: String,
    #[serde(default)]
    input_tokens: u64,
    #[serde(default)]
    output_tokens: u64,
    #[serde(default)]
    cache_creation_input_tokens: u64,
    #[serde(default)]
    cache_read_input_tokens: u64,
    cache_creation: Option<CacheCreation>,
}

fn split_writes(total: u64, c: &Option<CacheCreation>) -> (u64, u64) {
    match c {
        Some(c) if c.ephemeral_5m_input_tokens + c.ephemeral_1h_input_tokens > 0 => {
            (c.ephemeral_5m_input_tokens, c.ephemeral_1h_input_tokens)
        }
        _ => (total, 0),
    }
}

/// Repeated lines for one message can show usage growing as it streams, so
/// each channel keeps its largest value.
fn merge_max(a: &mut Usage, b: &Usage) {
    a.input = a.input.max(b.input);
    a.output = a.output.max(b.output);
    a.cache_read = a.cache_read.max(b.cache_read);
    a.cache_write = a.cache_write.max(b.cache_write);
    a.cache_write_1h = a.cache_write_1h.max(b.cache_write_1h);
    a.reasoning = a.reasoning.max(b.reasoning);
}

#[derive(Deserialize, Default)]
struct CacheCreation {
    #[serde(default)]
    ephemeral_5m_input_tokens: u64,
    #[serde(default)]
    ephemeral_1h_input_tokens: u64,
}

#[derive(Deserialize, Default)]
struct OutDetails {
    #[serde(default)]
    thinking_tokens: u64,
}

#[derive(Default)]
struct State {
    custom_title: Option<String>,
    ai_title: Option<String>,
    summary: Option<String>,
    first_prompt: Option<String>,
    cwd: Option<String>,
    entrypoint: Option<String>,
    started: i64,
    updated: i64,
    /// Claude Code writes one line per content block, all carrying the same
    /// message id, request id and usage, so usage is keyed by both and counted once.
    usage: HashMap<String, (i32, String, Usage)>,
    anon: u32,
}

impl State {
    fn add_usage(&mut self, key: String, day: i32, model: &str, u: Usage) {
        match self.usage.get_mut(&key) {
            Some(e) => merge_max(&mut e.2, &u),
            None => {
                self.usage.insert(key, (day, model.to_string(), u));
            }
        }
    }

    fn line(&mut self, l: &str, main: bool) {
        let wanted = l.contains("\"usage\"")
            || l.contains("\"type\":\"user\"")
            || l.contains("Title\"")
            || l.contains("\"type\":\"summary\"");
        if !wanted {
            return;
        }
        let Ok(v) = serde_json::from_str::<Line>(l) else {
            return;
        };
        let ts = v.timestamp.as_deref().and_then(parse_iso);
        if let Some(ts) = ts {
            if self.started == 0 || ts < self.started {
                self.started = ts;
            }
            self.updated = self.updated.max(ts);
        }
        if main {
            if self.cwd.is_none() {
                self.cwd = v
                    .cwd
                    .as_deref()
                    .filter(|c| !c.is_empty())
                    .map(str::to_string);
            }
            if self.entrypoint.is_none() {
                self.entrypoint = v.entrypoint.as_deref().map(str::to_string);
            }
            if let Some(t) = v.custom_title.filter(|t| !t.trim().is_empty()) {
                self.custom_title = Some(t);
            }
            if let Some(t) = v.ai_title.filter(|t| !t.trim().is_empty()) {
                self.ai_title = Some(t);
            }
            if v.t.as_deref() == Some("summary") {
                if let Some(t) = v.summary.filter(|t| !t.trim().is_empty()) {
                    self.summary = Some(t);
                }
            }
        }
        let Some(msg) = v.message else { return };
        match v.t.as_deref() {
            Some("user")
                if main
                    && self.first_prompt.is_none()
                    && v.sidechain != Some(true)
                    && v.meta != Some(true) =>
            {
                self.first_prompt = msg.content.and_then(prompt_text);
            }
            Some("assistant") => {
                let Some(u) = msg.usage else { return };
                let model = msg.model.as_deref().unwrap_or("claude");
                if model == "<synthetic>" {
                    return;
                }
                let (w5, w1h) = split_writes(u.cache_creation_input_tokens, &u.cache_creation);
                let usage = Usage {
                    input: u.input_tokens,
                    output: u.output_tokens,
                    cache_read: u.cache_read_input_tokens,
                    cache_write: w5,
                    cache_write_1h: w1h,
                    reasoning: u
                        .output_tokens_details
                        .as_ref()
                        .map_or(0, |d| d.thinking_tokens),
                };
                // Same key as Claude Code's own accounting: message id plus request id.
                let key = match (msg.id.as_deref(), v.request_id.as_deref()) {
                    (None, None) => {
                        self.anon += 1;
                        format!("#{}", self.anon)
                    }
                    (id, req) => format!("{}:{}", id.unwrap_or(""), req.unwrap_or("")),
                };
                let day = local_day(ts.unwrap_or(self.updated));
                for (i, it) in u.iterations.iter().enumerate() {
                    if it.kind != "advisor_message"
                        || it.model.is_empty()
                        || it.model == "<synthetic>"
                    {
                        continue;
                    }
                    let (a5, a1h) =
                        split_writes(it.cache_creation_input_tokens, &it.cache_creation);
                    let au = Usage {
                        input: it.input_tokens,
                        output: it.output_tokens,
                        cache_read: it.cache_read_input_tokens,
                        cache_write: a5,
                        cache_write_1h: a1h,
                        reasoning: 0,
                    };
                    self.add_usage(format!("{key}:advisor:{i}"), day, &it.model, au);
                }
                self.add_usage(key, day, model, usage);
            }
            _ => {}
        }
    }
}

/// The text of a typed prompt, skipping tool results, slash-command wrappers
/// (`<command-name>`) and interruption markers.
pub(crate) fn prompt_text(raw: &RawValue) -> Option<String> {
    let v: serde_json::Value = serde_json::from_str(raw.get()).ok()?;
    let text = match v {
        serde_json::Value::String(s) => s,
        serde_json::Value::Array(blocks) => blocks.iter().find_map(|b| {
            (b.get("type")?.as_str()? == "text")
                .then(|| b.get("text")?.as_str().map(str::to_string))
                .flatten()
        })?,
        _ => return None,
    };
    let t = text.trim();
    if t.is_empty() || t.starts_with('<') || t.starts_with('[') || t.starts_with("Caveat:") {
        None
    } else {
        Some(clean_title(t, 140))
    }
}

pub fn client_name(entrypoint: &str) -> String {
    match entrypoint {
        "cli" => "Claude Code CLI".into(),
        "t3-code" | "t3" | "t3code" => "T3 Code".into(),
        "claude-vscode" => "Claude Code · VS Code".into(),
        "claude-desktop" => "Claude Desktop".into(),
        e if e.starts_with("sdk") => "Agent SDK".into(),
        "" => "Claude Code".into(),
        e => e.to_string(),
    }
}

pub fn parse(job: &Job) -> Option<Session> {
    let main = &job.files[0];
    let sid = main.file_stem()?.to_string_lossy().into_owned();
    if !super::valid_id(&sid) {
        return None;
    }
    let mut st = State::default();
    for (i, f) in job.files.iter().enumerate() {
        for_each_line(f, |l| st.line(l, i == 0));
    }
    if st.usage.is_empty() && st.first_prompt.is_none() && st.custom_title.is_none() {
        // Empty shells (opened and closed without a prompt) stay listed: they
        // still take space, which is the point of cleaning them up.
        if job.stamp.size == 0 {
            return None;
        }
    }
    if st.started == 0 {
        st.started = job.stamp.mtime;
        st.updated = job.stamp.mtime;
    }

    let mut merged: HashMap<(i32, String), Usage> = HashMap::new();
    let messages = st.usage.len() as u32;
    for (_, (day, model, u)) in st.usage.drain() {
        merged.entry((day, model)).or_default().add(&u);
    }
    let mut buckets: Vec<Bucket> = merged
        .into_iter()
        .map(|((day, model), usage)| Bucket {
            day,
            model,
            usage,
            reported_cost: None,
            cost: None,
        })
        .collect();
    buckets.sort_by_key(|b| b.day);

    // Storage: the logs, the session's side folder (subagents, tool output),
    // its edit checkpoints and its todo lists.
    let claude_dir = main.parent()?.parent()?.parent()?.to_path_buf();
    let mut paths: Vec<PathBuf> = vec![main.clone()];
    let mut bytes = file_size(main);
    let side = main.with_extension("");
    let history = claude_dir.join("file-history").join(&sid);
    for d in [side, history] {
        if d.is_dir() {
            bytes += dir_size(&d);
            paths.push(d);
        }
    }
    if let Ok(rd) = fs::read_dir(claude_dir.join("todos")) {
        for e in rd.flatten() {
            if e.file_name().to_string_lossy().starts_with(&sid) {
                bytes += e.metadata().map(|m| m.len()).unwrap_or(0);
                paths.push(e.path());
            }
        }
    }

    let folder = match &st.cwd {
        Some(c) => norm_folder(c),
        None => decode_project_dir(main.parent()?.file_name()?.to_str()?),
    };
    let title = st
        .custom_title
        .or(st.ai_title)
        .or(st.summary)
        .or(st.first_prompt)
        .map(|t| clean_title(&t, 140))
        .unwrap_or_else(|| "Untitled session".to_string());

    Some(Session {
        provider: Provider::ClaudeCode,
        client: client_name(st.entrypoint.as_deref().unwrap_or("")),
        id: sid,
        title,
        folder,
        started: st.started,
        updated: st.updated.max(st.started),
        bytes,
        paths,
        buckets,
        tracks_tokens: true,
        messages,
        db: None,
    })
}

/// `C--ADITYA-K-DOCS-Dev` → `C:\ADITYA-K-DOCS-Dev`. Lossy (spaces and dashes
/// look the same), so only used when no log line carries the real `cwd`.
fn decode_project_dir(name: &str) -> String {
    #[cfg(target_os = "linux")]
    if name.starts_with('-') {
        let guessed = name.replace('-', "/");
        if Path::new(&guessed).is_dir() {
            return norm_folder(&guessed);
        }
    }
    let b = name.as_bytes();
    if b.len() > 3 && b[1] == b'-' && b[2] == b'-' {
        norm_folder(&format!(
            "{}:\\{}",
            &name[..1],
            name[3..].replace('-', "\\")
        ))
    } else {
        norm_folder(name)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_each_message_once_and_splits_cache_writes() {
        let mut st = State::default();
        let a = r#"{"type":"assistant","timestamp":"2026-12-01T10:00:00Z","message":{"id":"m1","model":"claude-opus-5-5","usage":{"input_tokens":2,"cache_creation_input_tokens":100,"cache_read_input_tokens":50,"output_tokens":10,"cache_creation":{"ephemeral_5m_input_tokens":40,"ephemeral_1h_input_tokens":60}}}}"#;
        st.line(a, true);
        st.line(a, true);
        let u = &st.usage["m1:"].2;
        assert_eq!(st.usage.len(), 1);
        assert_eq!(
            (
                u.input,
                u.output,
                u.cache_read,
                u.cache_write,
                u.cache_write_1h
            ),
            (2, 10, 50, 40, 60)
        );
    }

    #[test]
    fn keeps_the_largest_usage_per_request_and_counts_advisors() {
        let mut st = State::default();
        let early = r#"{"type":"assistant","requestId":"r1","timestamp":"2026-12-01T10:00:00Z","message":{"id":"m1","model":"claude-opus-5-5","usage":{"input_tokens":5,"output_tokens":1}}}"#;
        let late = r#"{"type":"assistant","requestId":"r1","timestamp":"2026-12-01T10:00:01Z","message":{"id":"m1","model":"claude-opus-5-5","usage":{"input_tokens":5,"output_tokens":90,"iterations":[{"type":"advisor_message","model":"claude-fable-5-2","input_tokens":7,"output_tokens":3}]}}}"#;
        st.line(early, true);
        st.line(late, true);
        st.line(early, true);
        assert_eq!(st.usage["m1:r1"].2.output, 90);
        assert_eq!(st.usage["m1:r1:advisor:0"].1, "claude-fable-5-2");
        assert_eq!(st.usage.len(), 2);
    }

    #[test]
    fn titles_prefer_custom_then_first_real_prompt() {
        let mut st = State::default();
        st.line(r#"{"type":"user","message":{"role":"user","content":"<command-name>/clear</command-name>"}}"#, true);
        st.line(r#"{"type":"user","cwd":"c:/work/app","message":{"role":"user","content":[{"type":"text","text":"Fix the   login bug"}]}}"#, true);
        assert_eq!(st.first_prompt.as_deref(), Some("Fix the login bug"));
        assert_eq!(st.cwd.as_deref(), Some("c:/work/app"));
        st.line(
            r#"{"type":"custom-title","customTitle":"Login fix","sessionId":"x"}"#,
            true,
        );
        assert_eq!(st.custom_title.as_deref(), Some("Login fix"));
    }

    #[test]
    fn decodes_project_dirs() {
        assert_eq!(decode_project_dir("C--Users-me-app"), "C:\\Users\\me\\app");
    }
}
