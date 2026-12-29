//! Codex (CLI, desktop app, VS Code, and wrappers such as T3 Code that run
//! the Codex app server): `~/.codex/sessions/YYYY/MM/DD/rollout-*.jsonl` plus
//! `~/.codex/archived_sessions`, including zstd-compressed `.jsonl.zst`
//! rollouts. The `originator` field names the client.

use super::{for_each_line, stamp_of, walk, Job, Kind};
use crate::model::{clean_title, norm_folder, Bucket, Provider, Session, Usage};
use crate::time::{local_day, parse_iso};
use serde::Deserialize;
use serde_json::value::RawValue;
use std::borrow::Cow;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

fn codex_dirs(home: &Path) -> Vec<PathBuf> {
    let default = home.join(".codex");
    let mut dirs = vec![default.clone()];
    let configured = super::agent_home("CODEX_HOME", default);
    if !dirs.contains(&configured) {
        dirs.push(configured);
    }
    if let Some(root) = super::source("codex_home") {
        dirs.push(root);
    }
    let wrappers = super::source("t3_home")
        .unwrap_or_else(|| home.join(".t3"))
        .join("userdata/providers/codex");
    if let Ok(entries) = std::fs::read_dir(wrappers) {
        dirs.extend(entries.flatten().map(|entry| entry.path().join("shadow")));
    }
    dirs
}

pub fn jobs(home: &Path, out: &mut Vec<Job>) {
    let mut files = Vec::new();
    for codex in codex_dirs(home) {
        for dir in ["sessions", "archived_sessions"] {
            walk(&codex.join(dir), ".jsonl", &mut files);
            walk(&codex.join(dir), ".jsonl.zst", &mut files);
        }
    }
    // Configured homes may point at one of the default or T3 locations.
    files.sort_unstable();
    files.dedup();
    for f in files {
        let stamp = stamp_of(std::slice::from_ref(&f));
        out.push(Job {
            key: f.clone(),
            files: vec![f],
            stamp,
            kind: Kind::Codex,
        });
    }
}

pub fn deduplicate(sessions: &mut Vec<Session>) {
    let mut unique: Vec<Session> = Vec::with_capacity(sessions.len());
    let mut codex_ids: HashMap<String, usize> = HashMap::new();
    for mut session in sessions.drain(..) {
        if session.provider == Provider::Codex {
            if let Some(&idx) = codex_ids.get(&session.id) {
                let kept = &mut unique[idx];
                let quality = |s: &Session| {
                    let tokens = s.buckets.iter().map(|b| b.usage.total()).sum::<u64>();
                    (tokens, s.updated, s.messages)
                };
                if quality(&session) > quality(kept) {
                    std::mem::swap(kept, &mut session);
                }
                kept.updated = kept.updated.max(session.updated);
                if session.client == "T3 Code" {
                    kept.client = session.client;
                }
                for path in session.paths {
                    if !kept.paths.contains(&path) {
                        kept.bytes += super::file_size(&path);
                        kept.paths.push(path);
                    }
                }
                continue;
            }
            codex_ids.insert(session.id.clone(), unique.len());
        }
        unique.push(session);
    }
    *sessions = unique;
}

#[derive(Deserialize)]
struct Line<'a> {
    #[serde(borrow)]
    timestamp: Option<Cow<'a, str>>,
    #[serde(rename = "type", borrow)]
    t: Option<Cow<'a, str>>,
    #[serde(borrow)]
    payload: Option<&'a RawValue>,
}

#[derive(Deserialize)]
struct Meta {
    id: Option<String>,
    timestamp: Option<String>,
    cwd: Option<String>,
    originator: Option<String>,
}

#[derive(Deserialize)]
struct TurnContext {
    model: Option<String>,
    cwd: Option<String>,
}

#[derive(Deserialize)]
struct Event<'a> {
    #[serde(rename = "type", borrow)]
    t: Option<Cow<'a, str>>,
    #[serde(borrow)]
    message: Option<&'a RawValue>,
    info: Option<Info>,
}

#[derive(Deserialize)]
struct Info {
    total_token_usage: Option<Totals>,
}

#[derive(Deserialize, Default, Clone, Copy, PartialEq)]
struct Totals {
    #[serde(default)]
    input_tokens: u64,
    #[serde(default)]
    cached_input_tokens: u64,
    #[serde(default)]
    cache_write_input_tokens: u64,
    #[serde(default)]
    output_tokens: u64,
    #[serde(default)]
    reasoning_output_tokens: u64,
}

impl Totals {
    fn minus(&self, o: &Totals) -> Option<Totals> {
        Some(Totals {
            input_tokens: self.input_tokens.checked_sub(o.input_tokens)?,
            cached_input_tokens: self
                .cached_input_tokens
                .checked_sub(o.cached_input_tokens)?,
            cache_write_input_tokens: self
                .cache_write_input_tokens
                .checked_sub(o.cache_write_input_tokens)?,
            output_tokens: self.output_tokens.checked_sub(o.output_tokens)?,
            reasoning_output_tokens: self
                .reasoning_output_tokens
                .checked_sub(o.reasoning_output_tokens)?,
        })
    }

    /// OpenAI counts cached tokens inside `input_tokens`; split them out.
    fn usage(&self) -> Usage {
        Usage {
            input: self.input_tokens.saturating_sub(self.cached_input_tokens),
            output: self.output_tokens,
            cache_read: self.cached_input_tokens,
            cache_write: self.cache_write_input_tokens,
            cache_write_1h: 0,
            reasoning: self.reasoning_output_tokens,
        }
    }
}

#[derive(Default)]
struct State {
    id: Option<String>,
    cwd: Option<String>,
    originator: Option<String>,
    model: Option<String>,
    first_prompt: Option<String>,
    started: i64,
    updated: i64,
    last: Totals,
    buckets: HashMap<(i32, String), Usage>,
    messages: u32,
}

impl State {
    fn line(&mut self, l: &str) {
        let wanted = l.contains("\"session_meta\"")
            || l.contains("\"turn_context\"")
            || l.contains("\"token_count\"")
            || l.contains("\"user_message\"");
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
        let Some(p) = v.payload else { return };
        match v.t.as_deref() {
            Some("session_meta") => {
                if let Ok(m) = serde_json::from_str::<Meta>(p.get()) {
                    self.id = self.id.take().or(m.id);
                    self.cwd = self.cwd.take().or(m.cwd);
                    self.originator = self.originator.take().or(m.originator);
                    if let Some(t) = m.timestamp.as_deref().and_then(parse_iso) {
                        if self.started == 0 || t < self.started {
                            self.started = t;
                        }
                    }
                }
            }
            Some("turn_context") => {
                if let Ok(tc) = serde_json::from_str::<TurnContext>(p.get()) {
                    if tc.model.is_some() {
                        self.model = tc.model;
                    }
                    if self.cwd.is_none() {
                        self.cwd = tc.cwd;
                    }
                }
            }
            Some("event_msg") => {
                let Ok(ev) = serde_json::from_str::<Event>(p.get()) else {
                    return;
                };
                match ev.t.as_deref() {
                    Some("user_message") => {
                        self.messages += 1;
                        if self.first_prompt.is_none() {
                            let text = ev
                                .message
                                .and_then(|m| serde_json::from_str::<String>(m.get()).ok());
                            if let Some(t) = text {
                                let t = t.trim();
                                if !t.is_empty() && !t.starts_with('<') {
                                    self.first_prompt = Some(clean_title(t, 140));
                                }
                            }
                        }
                    }
                    Some("token_count") => {
                        let Some(total) = ev.info.and_then(|i| i.total_token_usage) else {
                            return;
                        };
                        // Totals are cumulative; a smaller total means the
                        // counter restarted (a resumed session), so count it whole.
                        let delta = total.minus(&self.last).unwrap_or(total);
                        self.last = total;
                        let u = delta.usage();
                        if u.is_zero() {
                            return;
                        }
                        let model = self.model.clone().unwrap_or_else(|| "unknown".to_string());
                        let day = local_day(ts.unwrap_or(self.updated));
                        self.buckets.entry((day, model)).or_default().add(&u);
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }
}

pub fn client_name(originator: &str) -> String {
    let o = originator.to_ascii_lowercase();
    if o.contains("t3") {
        "T3 Code".into()
    } else if o.contains("vscode") {
        "Codex · VS Code".into()
    } else if o.contains("desktop")
        || matches!(
            o.as_str(),
            "codex app" | "codex_app" | "codex-app" | "chatgpt" | "chatgpt-app"
        )
    {
        "Codex app".into()
    } else if o.contains("exec") {
        "Codex exec".into()
    } else if o.contains("cli") || o == "codex-tui" || o.is_empty() {
        "Codex CLI".into()
    } else {
        originator.to_string()
    }
}

pub fn parse(job: &Job) -> Option<Session> {
    let mut st = State::default();
    for_each_line(&job.key, |l| st.line(l));
    if st.id.is_none() && st.buckets.is_empty() {
        return None;
    }
    if st.started == 0 {
        st.started = job.stamp.mtime;
    }
    let mut buckets: Vec<Bucket> = st
        .buckets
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
    let id = st.id.unwrap_or_else(|| {
        job.key
            .file_stem()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned()
    });
    Some(Session {
        provider: Provider::Codex,
        // T3 mirrors app and CLI rollouts too. The log identifies the actual client.
        client: client_name(st.originator.as_deref().unwrap_or("")),
        id,
        title: st
            .first_prompt
            .unwrap_or_else(|| "Untitled session".to_string()),
        folder: norm_folder(st.cwd.as_deref().unwrap_or("")),
        started: st.started,
        updated: st.updated.max(st.started),
        bytes: job.stamp.size,
        paths: vec![job.key.clone()],
        buckets,
        tracks_tokens: true,
        messages: st.messages,
        db: None,
    })
}

/// Codex keeps thread names (set by the user or generated) in
/// `session_index.jsonl`; later lines win.
pub fn apply_titles(home: &Path, sessions: &mut [Session]) {
    #[derive(Deserialize)]
    struct Entry {
        id: String,
        thread_name: Option<String>,
    }
    let mut names: HashMap<String, String> = HashMap::new();
    for dir in codex_dirs(home) {
        for_each_line(&dir.join("session_index.jsonl"), |l| {
            if let Ok(e) = serde_json::from_str::<Entry>(l) {
                if let Some(n) = e.thread_name.filter(|n| !n.trim().is_empty()) {
                    names.insert(e.id, n);
                }
            }
        });
    }
    for s in sessions
        .iter_mut()
        .filter(|s| s.provider == Provider::Codex)
    {
        if let Some(n) = names.get(&s.id) {
            s.title = clean_title(n, 140);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_shared_rollouts_once_and_keeps_the_more_complete_copy() {
        let root = std::env::temp_dir().join(format!("ledger-codex-test-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let mut sessions = Vec::new();
        let root = root.join("userdata/providers/codex/test/shadow");
        std::fs::create_dir_all(&root).unwrap();
        for (name, input) in [("shared", 100), ("shadow", 300)] {
            let key = root.join(format!("{name}.jsonl"));
            let lines = [
                serde_json::json!({"type":"session_meta","payload":{"id":"same","originator":"codex-tui"}}),
                serde_json::json!({"type":"event_msg","payload":{"type":"token_count","info":{"total_token_usage":{"input_tokens":input}}}}),
            ];
            std::fs::write(
                &key,
                lines
                    .iter()
                    .map(ToString::to_string)
                    .collect::<Vec<_>>()
                    .join("\n"),
            )
            .unwrap();
            let job = Job {
                stamp: stamp_of(std::slice::from_ref(&key)),
                files: vec![key.clone()],
                key,
                kind: Kind::Codex,
            };
            sessions.push(parse(&job).unwrap());
        }
        deduplicate(&mut sessions);
        for session in &sessions {
            for path in &session.paths {
                std::fs::remove_file(path).unwrap();
            }
        }
        for dir in root.ancestors().take(6) {
            std::fs::remove_dir(dir).unwrap();
        }
        assert_eq!(sessions.len(), 1);
        assert_eq!(sessions[0].client, "Codex CLI");
        assert_eq!(sessions[0].paths.len(), 2);
        assert_eq!(sessions[0].buckets[0].model, "unknown");
        assert_eq!(sessions[0].buckets[0].usage.input, 300);
    }

    #[test]
    fn cumulative_totals_become_daily_deltas() {
        let mut st = State::default();
        st.line(r#"{"timestamp":"2026-12-06T11:47:18Z","type":"session_meta","payload":{"id":"t1","cwd":"C:\\w\\app","originator":"T3 Code"}}"#);
        st.line(r#"{"timestamp":"2026-12-06T11:47:19Z","type":"turn_context","payload":{"model":"gpt-6.2-sol"}}"#);
        st.line(r#"{"timestamp":"2026-12-06T11:48:00Z","type":"event_msg","payload":{"type":"token_count","info":{"total_token_usage":{"input_tokens":1000,"cached_input_tokens":400,"output_tokens":50,"reasoning_output_tokens":10}}}}"#);
        st.line(r#"{"timestamp":"2026-12-06T11:49:00Z","type":"event_msg","payload":{"type":"token_count","info":{"total_token_usage":{"input_tokens":1500,"cached_input_tokens":900,"output_tokens":80,"reasoning_output_tokens":10}}}}"#);
        st.line(r#"{"timestamp":"2026-12-06T11:49:01Z","type":"event_msg","payload":{"type":"token_count","info":null}}"#);
        let total = st.buckets.values().fold(Usage::default(), |mut a, u| {
            a.add(u);
            a
        });
        assert_eq!(
            (total.input, total.cache_read, total.output),
            (600, 900, 80)
        );
        assert_eq!(client_name(st.originator.as_deref().unwrap()), "T3 Code");
        assert_eq!(st.buckets.keys().next().unwrap().1, "gpt-6.2-sol");
    }
}
