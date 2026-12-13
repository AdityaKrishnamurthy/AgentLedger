//! OpenCode: one SQLite database, `~/.local/share/opencode/opencode.db`.
//! Opened read-only. Deleting goes through `opencode session delete`, so
//! OpenCode itself keeps its tables consistent.

use crate::model::{clean_title, norm_folder, Bucket, Provider, Session, Usage};
use crate::time::local_day;
use rusqlite::{Connection, OpenFlags};
use serde::Deserialize;
use std::collections::HashMap;
use std::path::Path;

#[derive(Deserialize)]
struct Msg {
    role: Option<String>,
    #[serde(default)]
    cost: f64,
    tokens: Option<Tokens>,
    #[serde(rename = "modelID")]
    model: Option<String>,
}

#[derive(Deserialize, Default)]
struct Tokens {
    #[serde(default)]
    input: u64,
    #[serde(default)]
    output: u64,
    #[serde(default)]
    reasoning: u64,
    #[serde(default)]
    cache: CacheTokens,
}

#[derive(Deserialize, Default)]
struct CacheTokens {
    #[serde(default)]
    read: u64,
    #[serde(default)]
    write: u64,
}

pub fn open_ro(path: &Path) -> rusqlite::Result<Connection> {
    let c = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    c.execute_batch("PRAGMA cache_size=-256; PRAGMA query_only=1;")?;
    Ok(c)
}

struct Row {
    id: String,
    parent: Option<String>,
    dir: String,
    title: String,
    created: i64,
    updated: i64,
}

fn root(parent: &HashMap<&str, &str>, id: &str) -> String {
    let mut cur = id.to_string();
    for _ in 0..16 {
        match parent.get(cur.as_str()) {
            Some(p) => cur = p.to_string(),
            None => break,
        }
    }
    cur
}

pub fn scan(home: &Path) -> Result<Vec<Session>, String> {
    #[cfg(target_os = "windows")]
    let data = home.join(".local").join("share");
    #[cfg(target_os = "linux")]
    let data = crate::store::xdg_home("XDG_DATA_HOME", home, ".local/share");
    let db = data.join("opencode").join("opencode.db");
    if !db.exists() {
        return Ok(Vec::new());
    }
    let c = open_ro(&db).map_err(|e| e.to_string())?;
    let rows: Vec<Row> = c
        .prepare("SELECT id, parent_id, directory, title, time_created, time_updated FROM session")
        .and_then(|mut st| {
            st.query_map([], |r| {
                Ok(Row {
                    id: r.get(0)?,
                    parent: r.get(1)?,
                    dir: r.get::<_, Option<String>>(2)?.unwrap_or_default(),
                    title: r.get::<_, Option<String>>(3)?.unwrap_or_default(),
                    created: r.get::<_, Option<i64>>(4)?.unwrap_or(0) / 1000,
                    updated: r.get::<_, Option<i64>>(5)?.unwrap_or(0) / 1000,
                })
            })?
            .collect()
        })
        .map_err(|e| e.to_string())?;

    // Subagent sessions roll up into the session that spawned them.
    let parent: HashMap<&str, &str> = rows
        .iter()
        .filter_map(|r| r.parent.as_deref().map(|p| (r.id.as_str(), p)))
        .collect();
    let root_of = |id: &str| root(&parent, id);

    type DailyUsage = HashMap<(i32, String), (Usage, f64)>;
    let mut buckets: HashMap<String, DailyUsage> = HashMap::new();
    let mut messages: HashMap<String, u32> = HashMap::new();
    let mut bytes: HashMap<String, u64> = HashMap::new();
    {
        let mut st = c
            .prepare("SELECT session_id, time_created, data FROM message")
            .map_err(|e| e.to_string())?;
        let mut q = st.query([]).map_err(|e| e.to_string())?;
        while let Ok(Some(r)) = q.next() {
            let (Ok(sid), Ok(t), Ok(data)) = (
                r.get::<_, String>(0),
                r.get::<_, i64>(1),
                r.get_ref(2).and_then(|v| v.as_str().map_err(Into::into)),
            ) else {
                continue;
            };
            let root = root_of(&sid);
            *bytes.entry(root.clone()).or_default() += data.len() as u64;
            let Ok(m) = serde_json::from_str::<Msg>(data) else {
                continue;
            };
            match m.role.as_deref() {
                Some("user") => *messages.entry(root).or_default() += 1,
                Some("assistant") => {
                    let Some(tk) = m.tokens else { continue };
                    let u = Usage {
                        input: tk.input,
                        output: tk.output + tk.reasoning,
                        cache_read: tk.cache.read,
                        cache_write: tk.cache.write,
                        cache_write_1h: 0,
                        reasoning: tk.reasoning,
                    };
                    if u.is_zero() && m.cost == 0.0 {
                        continue;
                    }
                    let model = m.model.unwrap_or_else(|| "unknown".to_string());
                    let e = buckets
                        .entry(root)
                        .or_default()
                        .entry((local_day(t / 1000), model))
                        .or_default();
                    e.0.add(&u);
                    e.1 += m.cost;
                }
                _ => {}
            }
        }
    }
    if let Ok(mut st) =
        c.prepare("SELECT session_id, SUM(LENGTH(data)) FROM part GROUP BY session_id")
    {
        if let Ok(mut q) = st.query([]) {
            while let Ok(Some(r)) = q.next() {
                if let (Ok(sid), Ok(n)) = (r.get::<_, String>(0), r.get::<_, i64>(1)) {
                    *bytes.entry(root_of(&sid)).or_default() += n.max(0) as u64;
                }
            }
        }
    }

    let mut out = Vec::new();
    for r in rows.iter().filter(|r| r.parent.is_none()) {
        let mut b: Vec<Bucket> = buckets
            .remove(&r.id)
            .unwrap_or_default()
            .into_iter()
            .map(|((day, model), (usage, cost))| Bucket {
                day,
                model,
                usage,
                reported_cost: (cost > 0.0).then_some(cost),
                cost: None,
            })
            .collect();
        b.sort_by_key(|x| x.day);
        let title = if r.title.is_empty() || r.title.starts_with("New session - ") {
            "Untitled session".to_string()
        } else {
            clean_title(&r.title, 140)
        };
        out.push(Session {
            provider: Provider::OpenCode,
            client: "OpenCode".to_string(),
            id: r.id.clone(),
            title,
            folder: norm_folder(&r.dir),
            started: r.created,
            updated: r.updated.max(r.created),
            bytes: bytes.get(&r.id).copied().unwrap_or(0),
            paths: Vec::new(),
            buckets: b,
            tracks_tokens: true,
            messages: messages.get(&r.id).copied().unwrap_or(0),
            db: Some(crate::model::DbRef::OpenCode),
        });
    }
    Ok(out)
}
