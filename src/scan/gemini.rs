//! Gemini CLI: `~/.gemini/tmp/<project>/chats/session-*.json`, one JSON file
//! per chat with token counts on every model reply.

use super::{stamp_of, Job, Kind};
use crate::model::{clean_title, norm_folder, Bucket, Provider, Session, Usage};
use crate::time::{local_day, parse_iso};
use serde::Deserialize;
use serde_json::value::RawValue;
use std::collections::HashMap;
use std::fs;
use std::path::Path;

pub fn jobs(home: &Path, out: &mut Vec<Job>) {
    let Ok(rd) = fs::read_dir(super::gemini_dir(home).join("tmp")) else {
        return;
    };
    for proj in rd.flatten() {
        let Ok(chats) = fs::read_dir(proj.path().join("chats")) else {
            continue;
        };
        for e in chats.flatten() {
            let p = e.path();
            if p.extension().is_some_and(|x| x == "json") {
                let stamp = stamp_of(std::slice::from_ref(&p));
                out.push(Job {
                    key: p.clone(),
                    files: vec![p],
                    stamp,
                    kind: Kind::Gemini,
                });
            }
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ChatFile<'a> {
    session_id: Option<String>,
    start_time: Option<String>,
    last_updated: Option<String>,
    summary: Option<String>,
    #[serde(borrow, default)]
    messages: Vec<ChatMsg<'a>>,
}

#[derive(Deserialize)]
struct ChatMsg<'a> {
    timestamp: Option<String>,
    #[serde(rename = "type")]
    t: Option<String>,
    #[serde(borrow)]
    content: Option<&'a RawValue>,
    tokens: Option<Tokens>,
    model: Option<String>,
}

#[derive(Deserialize, Default)]
struct Tokens {
    #[serde(default)]
    input: u64,
    #[serde(default)]
    output: u64,
    #[serde(default)]
    cached: u64,
    #[serde(default)]
    thoughts: u64,
    #[serde(default)]
    tool: u64,
}

fn text_of(raw: &RawValue) -> Option<String> {
    let v: serde_json::Value = serde_json::from_str(raw.get()).ok()?;
    let s = match v {
        serde_json::Value::String(s) => s,
        serde_json::Value::Array(parts) => parts
            .iter()
            .find_map(|p| p.get("text").and_then(|t| t.as_str()).map(str::to_string))?,
        _ => return None,
    };
    let t = s.trim();
    (!t.is_empty() && !t.starts_with('/')).then(|| clean_title(t, 140))
}

/// `.project_root` in the project's tmp folder holds the real path.
fn project_folder(chat: &Path) -> String {
    let proj = chat.parent().and_then(Path::parent);
    proj.and_then(|p| fs::read_to_string(p.join(".project_root")).ok())
        .map(|s| norm_folder(&s))
        .unwrap_or_else(|| {
            proj.and_then(|p| p.file_name())
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default()
        })
}

pub fn parse(job: &Job) -> Option<Session> {
    let text = fs::read_to_string(&job.key).ok()?;
    let chat: ChatFile = serde_json::from_str(&text).ok()?;
    let mut started = chat.start_time.as_deref().and_then(parse_iso).unwrap_or(0);
    let mut updated = chat
        .last_updated
        .as_deref()
        .and_then(parse_iso)
        .unwrap_or(0);
    let mut first_prompt = None;
    let mut buckets: HashMap<(i32, String), Usage> = HashMap::new();
    let mut messages = 0;
    for m in &chat.messages {
        let ts = m.timestamp.as_deref().and_then(parse_iso);
        if let Some(ts) = ts {
            if started == 0 || ts < started {
                started = ts;
            }
            updated = updated.max(ts);
        }
        if m.t.as_deref() == Some("user") {
            messages += 1;
            if first_prompt.is_none() {
                first_prompt = m.content.and_then(text_of);
            }
        }
        if let Some(t) = &m.tokens {
            // Gemini counts cached and tool-prompt tokens inside `input`.
            let u = Usage {
                input: (t.input + t.tool).saturating_sub(t.cached),
                output: t.output + t.thoughts,
                cache_read: t.cached,
                cache_write: 0,
                cache_write_1h: 0,
                reasoning: t.thoughts,
            };
            let model = m.model.clone().unwrap_or_else(|| "gemini".to_string());
            let day = local_day(ts.unwrap_or(updated));
            buckets.entry((day, model)).or_default().add(&u);
        }
    }
    if started == 0 {
        started = job.stamp.mtime;
    }
    let mut paths = vec![job.key.clone()];
    let mut bytes = job.stamp.size;
    if let (Some(id), Some(proj)) = (&chat.session_id, job.key.parent().and_then(Path::parent)) {
        let side = proj.join(id);
        if super::valid_id(id) && side.is_dir() {
            bytes += super::dir_size(&side);
            paths.push(side);
        }
    }
    let mut buckets: Vec<Bucket> = buckets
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
    Some(Session {
        provider: Provider::GeminiCli,
        client: "Gemini CLI".to_string(),
        id: chat.session_id.clone().unwrap_or_else(|| {
            job.key
                .file_stem()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned()
        }),
        title: chat
            .summary
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .map(|s| clean_title(s, 140))
            .or(first_prompt)
            .unwrap_or_else(|| "Untitled chat".to_string()),
        folder: project_folder(&job.key),
        started,
        updated: updated.max(started),
        bytes,
        paths,
        buckets,
        tracks_tokens: true,
        messages,
        db: None,
    })
}
