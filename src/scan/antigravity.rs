//! Antigravity (IDE and CLI): `~/.gemini/antigravity*/conversation_summaries.db`.
//! Titles, folders and step counts are readable; token counts live in
//! undocumented protobuf blobs, so these sessions are listed without tokens.

use super::opencode::open_ro;
use super::{dir_size, file_size};
use crate::model::{clean_title, norm_folder, Provider, Session};
use crate::time::parse_iso;
use rusqlite::types::ValueRef;
use std::collections::HashSet;
use std::path::Path;

const HOMES: [(&str, &str); 3] = [
    ("antigravity", "Antigravity"),
    ("antigravity-cli", "Antigravity CLI"),
    ("antigravity-ide", "Antigravity"),
];

fn text(v: ValueRef<'_>) -> String {
    match v {
        ValueRef::Text(t) => String::from_utf8_lossy(t).into_owned(),
        ValueRef::Integer(i) => i.to_string(),
        _ => String::new(),
    }
}

/// `["file:///C:/My%20Dir/app"]` → `C:\My Dir\app`
fn first_workspace(uris: &str) -> String {
    let first = serde_json::from_str::<Vec<String>>(uris)
        .ok()
        .and_then(|v| v.into_iter().next())
        .unwrap_or_default();
    let path = first.strip_prefix("file:///").unwrap_or(&first);
    let bytes = path.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(b) = u8::from_str_radix(&path[i + 1..i + 3], 16) {
                out.push(b);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    norm_folder(&String::from_utf8_lossy(&out))
}

pub fn scan(home: &Path, out: &mut Vec<Session>, notes: &mut Vec<String>) {
    let mut seen = HashSet::new();
    for (dir, client) in HOMES {
        let base = home.join(".gemini").join(dir);
        let db = base.join("conversation_summaries.db");
        if !db.exists() {
            continue;
        }
        let res = open_ro(&db).and_then(|c| {
            let mut st = c.prepare(
                "SELECT conversation_id, title, preview, step_count, last_modified_time, \
                 workspace_uris, source FROM conversation_summaries WHERE step_count > 0",
            )?;
            let mut q = st.query([])?;
            while let Some(r) = q.next()? {
                let id = text(r.get_ref(0)?);
                if id.is_empty() || !seen.insert(id.clone()) {
                    continue;
                }
                let title = text(r.get_ref(1)?);
                let preview = text(r.get_ref(2)?);
                let steps: i64 = r.get::<_, Option<i64>>(3)?.unwrap_or(0);
                let modified = parse_iso(&text(r.get_ref(4)?)).unwrap_or(0);
                let folder = first_workspace(&text(r.get_ref(5)?));
                let source = text(r.get_ref(6)?);
                let client = if source.contains("CLI") { "Antigravity CLI" } else { client };

                // The IDE and the CLI share conversation ids, and either one's
                // folder can hold the files, so look in all of them.
                let mut bytes = 0;
                for (d, _) in HOMES {
                    let b = home.join(".gemini").join(d);
                    for f in [
                        b.join("conversations").join(format!("{id}.db")),
                        b.join("conversations").join(format!("{id}.db-wal")),
                        b.join("annotations").join(format!("{id}.pbtxt")),
                    ] {
                        bytes += file_size(&f);
                    }
                    bytes += dir_size(&b.join("brain").join(&id));
                }

                let name = if !title.trim().is_empty() {
                    clean_title(&title, 140)
                } else if !preview.trim().is_empty() {
                    clean_title(&preview, 140)
                } else {
                    "Untitled conversation".to_string()
                };
                out.push(Session {
                    provider: Provider::Antigravity,
                    client: client.to_string(),
                    id,
                    title: name,
                    folder,
                    started: modified,
                    updated: modified,
                    bytes,
                    paths: Vec::new(),
                    buckets: Vec::new(),
                    tracks_tokens: false,
                    messages: steps as u32,
                });
            }
            Ok(())
        });
        if let Err(e) = res {
            notes.push(format!("{client}: {e}"));
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn decodes_workspace_uris() {
        assert_eq!(
            super::first_workspace(r#"["file:///C:/ADITYA%20K/DOCS/Dev/InterviewIQ"]"#),
            "C:\\ADITYA K\\DOCS\\Dev\\InterviewIQ"
        );
    }
}
