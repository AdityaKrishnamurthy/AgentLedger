//! Freebuff (Codebuff): per-project chat directories under
//! `~/.config/manicode/projects/<project>/chats/<timestamp>/`.
//! Freebuff does not record per-request API token billing locally, so sessions
//! are tracked with `tracks_tokens: false` (counts, project folder, disk
//! usage, and Trash cleanup).

use crate::model::{clean_title, norm_folder, Provider, Session};
use crate::scan::dir_size;
use crate::time::{parse_iso, system_time};
use serde::Deserialize;
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ChatMeta {
    #[serde(default)]
    message_count: u32,
    first_prompt: Option<String>,
    messages_mtime_ms: Option<f64>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RunState {
    session_state: Option<SessionState>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SessionState {
    file_context: Option<FileContext>,
    main_agent_state: Option<MainAgentState>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct FileContext {
    project_root: Option<String>,
    cwd: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct MainAgentState {
    last_activity_at: Option<f64>,
}

fn project_roots(home: &Path) -> Vec<PathBuf> {
    if let Some(dir) = super::source("freebuff_projects") {
        return vec![dir];
    }
    let mut roots = Vec::new();
    let push_unique = |list: &mut Vec<PathBuf>, p: PathBuf| {
        if p.is_dir() && !list.contains(&p) {
            list.push(p);
        }
    };

    #[cfg(target_os = "linux")]
    {
        let xdg = crate::store::xdg_home("XDG_CONFIG_HOME", home, ".config")
            .join("manicode")
            .join("projects");
        push_unique(&mut roots, xdg);
        push_unique(
            &mut roots,
            home.join(".config").join("manicode").join("projects"),
        );
    }

    #[cfg(target_os = "windows")]
    {
        push_unique(
            &mut roots,
            home.join(".config").join("manicode").join("projects"),
        );
        for var in ["APPDATA", "LOCALAPPDATA"] {
            if let Some(base) = std::env::var_os(var).filter(|v| !v.is_empty()) {
                push_unique(
                    &mut roots,
                    PathBuf::from(base).join("manicode").join("projects"),
                );
            }
        }
    }

    roots
}

/// Converts a Freebuff chat folder name (`2026-12-12T16-55-51.017Z`) to an
/// ISO-8601 timestamp (`2026-12-12T16:55:51.017Z`) and parses it.
fn parse_chat_dir_time(name: &str) -> Option<i64> {
    let (date, rest) = name.split_once('T')?;
    let mut parts = rest.splitn(3, '-');
    let hh = parts.next()?;
    let mm = parts.next()?;
    let ss = parts.next()?;
    parse_iso(&format!("{date}T{hh}:{mm}:{ss}"))
}

fn dir_mtime(path: &Path) -> i64 {
    fs::metadata(path)
        .and_then(|m| m.modified())
        .map(system_time)
        .unwrap_or(0)
}

pub fn scan(home: &Path) -> Vec<Session> {
    let mut out = Vec::new();
    for root in project_roots(home) {
        scan_projects_dir(&root, &mut out);
    }
    out
}

pub fn scan_projects_dir(projects_dir: &Path, out: &mut Vec<Session>) {
    let Ok(projects) = fs::read_dir(projects_dir) else {
        return;
    };
    for proj in projects.flatten() {
        if !proj.file_type().is_ok_and(|t| t.is_dir()) {
            continue;
        }
        let proj_name = proj.file_name().to_string_lossy().into_owned();
        let chats_dir = proj.path().join("chats");
        let Ok(chats) = fs::read_dir(&chats_dir) else {
            continue;
        };
        for chat in chats.flatten() {
            if !chat.file_type().is_ok_and(|t| t.is_dir()) {
                continue;
            }
            let chat_path = chat.path();
            let chat_name = chat.file_name().to_string_lossy().into_owned();
            if let Some(session) = parse_chat_dir(&proj_name, &chat_name, &chat_path) {
                out.push(session);
            }
        }
    }
}

fn parse_chat_dir(proj_name: &str, chat_name: &str, chat_path: &Path) -> Option<Session> {
    let bytes = dir_size(chat_path);
    if bytes == 0 {
        return None;
    }

    let meta: Option<ChatMeta> = fs::read_to_string(chat_path.join("chat-meta.json"))
        .ok()
        .and_then(|raw| serde_json::from_str(&raw).ok());
    let run_state: Option<RunState> = fs::read_to_string(chat_path.join("run-state.json"))
        .ok()
        .and_then(|raw| serde_json::from_str(&raw).ok());

    let folder_raw = run_state
        .as_ref()
        .and_then(|rs| rs.session_state.as_ref())
        .and_then(|ss| ss.file_context.as_ref())
        .and_then(|fc| fc.project_root.as_deref().or(fc.cwd.as_deref()))
        .filter(|s| !s.is_empty())
        .unwrap_or(proj_name);

    let fallback_mtime = dir_mtime(chat_path);
    let started = parse_chat_dir_time(chat_name).unwrap_or(fallback_mtime);
    let meta_updated = meta
        .as_ref()
        .and_then(|m| m.messages_mtime_ms)
        .map(|ms| (ms / 1000.0) as i64);
    let state_updated = run_state
        .as_ref()
        .and_then(|rs| rs.session_state.as_ref())
        .and_then(|ss| ss.main_agent_state.as_ref())
        .and_then(|ma| ma.last_activity_at)
        .map(|ms| (ms / 1000.0) as i64);
    let updated = meta_updated
        .or(state_updated)
        .unwrap_or(fallback_mtime)
        .max(started);

    let title = meta
        .as_ref()
        .and_then(|m| m.first_prompt.as_deref())
        .map(|s| clean_title(s, 140))
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "Untitled session".to_string());

    let messages = meta.as_ref().map_or(0, |m| m.message_count);

    Some(Session {
        provider: Provider::Freebuff,
        client: "Freebuff".to_string(),
        id: format!("{proj_name}/{chat_name}"),
        title,
        folder: norm_folder(folder_raw),
        started,
        updated,
        bytes,
        paths: vec![chat_path.to_path_buf()],
        buckets: Vec::new(),
        tracks_tokens: false,
        messages,
        db: None,
    })
}

#[cfg(test)]
mod tests {
    use super::scan_projects_dir;
    use crate::model::Provider;
    use std::fs;

    #[test]
    fn scans_freebuff_chat_directories() {
        let dir = std::env::temp_dir().join(format!("al-freebuff-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let chat = dir
            .join("demo-proj")
            .join("chats")
            .join("2026-12-12T16-55-51.017Z");
        fs::create_dir_all(&chat).unwrap();
        fs::write(
            chat.join("chat-meta.json"),
            r#"{"messageCount":13,"firstPrompt":"Fix CI pipeline","messagesMtimeMs":1797101233663}"#,
        )
        .unwrap();
        fs::write(
            chat.join("run-state.json"),
            r#"{"sessionState":{"fileContext":{"projectRoot":"/tmp/demo-proj"}}}"#,
        )
        .unwrap();

        let mut sessions = Vec::new();
        scan_projects_dir(&dir, &mut sessions);
        assert_eq!(sessions.len(), 1);
        let s = &sessions[0];
        assert_eq!(s.provider, Provider::Freebuff);
        assert_eq!(s.client, "Freebuff");
        assert_eq!(s.title, "Fix CI pipeline");
        assert_eq!(s.messages, 13);
        assert!(!s.tracks_tokens);
        assert!(s.bytes > 0);
        assert_eq!(s.folder, crate::model::norm_folder("/tmp/demo-proj"));
        let _ = fs::remove_dir_all(&dir);
    }
}
