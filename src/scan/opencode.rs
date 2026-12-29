//! OpenCode: one SQLite database, `~/.local/share/opencode/opencode.db`.
//! Supports both the legacy `session`/`message`/`part` schema and the newer
//! `session_v2`/`session_message`/`session_part` schema. Opened read-only.
//! Deleting goes through `opencode session delete`, so OpenCode itself keeps
//! its tables consistent.

use crate::model::{clean_title, norm_folder, Bucket, Provider, Session, Usage};
use crate::time::local_day;
use rusqlite::{Connection, OpenFlags};
use serde::Deserialize;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

#[derive(Deserialize)]
#[serde(untagged)]
enum ModelField {
    Str(String),
    Obj {
        id: Option<String>,
        #[serde(rename = "providerID", alias = "providerId")]
        provider: Option<String>,
    },
}

#[derive(Deserialize)]
struct Msg {
    role: Option<String>,
    cost: Option<f64>,
    #[serde(rename = "providerID")]
    provider: Option<String>,
    tokens: Option<Tokens>,
    #[serde(rename = "modelID")]
    model_id: Option<String>,
    model: Option<ModelField>,
}

fn is_free_opencode(provider: Option<&str>, model: Option<&str>) -> bool {
    provider.is_some_and(|p| p == "opencode" || p.starts_with("opencode-"))
        && model.is_some_and(|m| m.ends_with("-free"))
}

impl Msg {
    fn model_name(&self) -> Option<&str> {
        if let Some(id) = self.model_id.as_deref().filter(|s| !s.is_empty()) {
            return Some(id);
        }
        match self.model.as_ref()? {
            ModelField::Str(s) if !s.is_empty() => Some(s.as_str()),
            ModelField::Obj { id: Some(s), .. } if !s.is_empty() => Some(s.as_str()),
            _ => None,
        }
    }

    fn provider_name(&self) -> Option<&str> {
        let nested = match self.model.as_ref() {
            Some(ModelField::Obj { provider, .. }) => provider.as_deref(),
            _ => None,
        };
        self.provider.as_deref().or(nested)
    }

    fn reported_cost(&self) -> Option<f64> {
        let cost = self.cost.filter(|cost| cost.is_finite() && *cost >= 0.0)?;
        // OpenCode writes a default zero even when a paid model has no recorded price.
        let free = is_free_opencode(self.provider_name(), self.model_name());
        (cost > 0.0 || free).then_some(cost)
    }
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
    /// Session-level totals stored by OpenCode v2 (includes compaction & title calls).
    totals: Option<Usage>,
    cost: f64,
    model: Option<(String, Option<String>)>,
}

fn parse_session_model(raw: Option<String>) -> Option<(String, Option<String>)> {
    let raw = raw?;
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Ok(mf) = serde_json::from_str::<ModelField>(trimmed) {
        return match mf {
            ModelField::Str(s) if !s.is_empty() => Some((s, None)),
            ModelField::Obj {
                id: Some(s),
                provider,
            } if !s.is_empty() => Some((s, provider)),
            _ => None,
        };
    }
    Some((trimmed.to_string(), None))
}

fn has_column(c: &Connection, table: &str, col: &str) -> bool {
    let sql = format!("PRAGMA table_info({table})");
    let Ok(mut st) = c.prepare(&sql) else {
        return false;
    };
    let Ok(mut q) = st.query([]) else {
        return false;
    };
    while let Ok(Some(r)) = q.next() {
        if r.get::<_, String>(1).ok().as_deref() == Some(col) {
            return true;
        }
    }
    false
}

fn root(parent: &HashMap<&str, &str>, id: &str) -> String {
    let mut cur = id.to_string();
    for _ in 0..parent.len() {
        match parent.get(cur.as_str()) {
            Some(p) => cur = p.to_string(),
            None => break,
        }
    }
    cur
}

fn has_table(c: &Connection, name: &str) -> bool {
    c.query_row(
        "SELECT 1 FROM sqlite_master WHERE type='table' AND name=?1 LIMIT 1",
        [name],
        |_| Ok(()),
    )
    .is_ok()
}

fn db_path(home: &Path) -> Option<PathBuf> {
    if let Some(path) = super::source("opencode_db") {
        return Some(path);
    }
    let data = super::agent_home("XDG_DATA_HOME", home.join(".local/share")).join("opencode");
    if let Some(override_path) = std::env::var_os("OPENCODE_DB").filter(|value| !value.is_empty()) {
        if override_path == ":memory:" {
            return None;
        }
        let db = data.join(override_path);
        return db.is_file().then_some(db);
    }

    let default = data.join("opencode.db");
    if default.is_file() {
        return Some(default);
    }
    #[cfg(target_os = "windows")]
    for var in ["LOCALAPPDATA", "APPDATA"] {
        if let Some(base) = std::env::var_os(var).filter(|value| !value.is_empty()) {
            let fallback = PathBuf::from(base).join("opencode/opencode.db");
            if fallback.is_file() {
                return Some(fallback);
            }
        }
    }
    None
}

pub fn scan(home: &Path) -> Result<Vec<Session>, String> {
    let Some(db) = db_path(home) else {
        return Ok(Vec::new());
    };
    scan_db(&db)
}

pub fn scan_db(db: &Path) -> Result<Vec<Session>, String> {
    if !db.exists() {
        return Ok(Vec::new());
    }
    let c = open_ro(db).map_err(|e| e.to_string())?;
    let v2 = has_table(&c, "session_v2");
    if !v2 && !has_table(&c, "session") {
        return Ok(Vec::new());
    }

    let session_table = if v2 { "session_v2" } else { "session" };
    let has_totals = has_column(&c, session_table, "tokens_input")
        && has_column(&c, session_table, "cost")
        && has_column(&c, session_table, "model");
    let session_sql = if has_totals {
        format!(
            "SELECT id, parent_id, directory, title, time_created, time_updated, \
             cost, tokens_input, tokens_output, tokens_reasoning, tokens_cache_read, \
             tokens_cache_write, model FROM {session_table}"
        )
    } else {
        format!(
            "SELECT id, parent_id, directory, title, time_created, time_updated \
             FROM {session_table}"
        )
    };
    let rows: Vec<Row> = c
        .prepare(&session_sql)
        .and_then(|mut st| {
            st.query_map([], |r| {
                let (totals, cost, model) = if has_totals {
                    let cost = r.get::<_, Option<f64>>(6)?.unwrap_or(0.0);
                    let ti = r.get::<_, Option<i64>>(7)?.unwrap_or(0).max(0) as u64;
                    let to = r.get::<_, Option<i64>>(8)?.unwrap_or(0).max(0) as u64;
                    let tr = r.get::<_, Option<i64>>(9)?.unwrap_or(0).max(0) as u64;
                    let tcr = r.get::<_, Option<i64>>(10)?.unwrap_or(0).max(0) as u64;
                    let tcw = r.get::<_, Option<i64>>(11)?.unwrap_or(0).max(0) as u64;
                    let model = parse_session_model(r.get::<_, Option<String>>(12)?);
                    let u = Usage {
                        input: ti,
                        output: to + tr,
                        cache_read: tcr,
                        cache_write: tcw,
                        cache_write_1h: 0,
                        reasoning: tr,
                    };
                    (
                        Some(u),
                        if cost.is_finite() && cost > 0.0 {
                            cost
                        } else {
                            0.0
                        },
                        model,
                    )
                } else {
                    (None, 0.0, None)
                };
                Ok(Row {
                    id: r.get(0)?,
                    parent: r.get(1)?,
                    dir: r.get::<_, Option<String>>(2)?.unwrap_or_default(),
                    title: r.get::<_, Option<String>>(3)?.unwrap_or_default(),
                    created: r.get::<_, Option<i64>>(4)?.unwrap_or(0) / 1000,
                    updated: r.get::<_, Option<i64>>(5)?.unwrap_or(0) / 1000,
                    totals,
                    cost,
                    model,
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

    type DailyUsage = HashMap<(i32, String, bool), (Usage, f64)>;
    let mut buckets: HashMap<String, DailyUsage> = HashMap::new();
    let mut latest: HashMap<String, i64> = HashMap::new();
    for row in &rows {
        let last = latest.entry(root_of(&row.id)).or_default();
        *last = (*last).max(row.created).max(row.updated);
    }
    let mut msg_usage_by_sid: HashMap<String, Usage> = HashMap::new();
    let mut msg_cost_by_sid: HashMap<String, f64> = HashMap::new();
    let mut last_model_by_sid: HashMap<String, (String, Option<String>)> = HashMap::new();
    let mut messages: HashMap<String, u32> = HashMap::new();
    let mut bytes: HashMap<String, u64> = HashMap::new();
    {
        let msg_sql = if v2 {
            "SELECT session_id, time_created, data, type FROM session_message"
        } else {
            "SELECT session_id, time_created, data, NULL FROM message"
        };
        let mut st = c.prepare(msg_sql).map_err(|e| e.to_string())?;
        let mut q = st.query([]).map_err(|e| e.to_string())?;
        while let Some(r) = q.next().map_err(|e| e.to_string())? {
            let (Ok(sid), Ok(t), Ok(data)) = (
                r.get::<_, String>(0),
                r.get::<_, i64>(1),
                r.get_ref(2).and_then(|v| v.as_str().map_err(Into::into)),
            ) else {
                continue;
            };
            let row_type = r.get::<_, Option<String>>(3).ok().flatten();
            let root = root_of(&sid);
            let last = latest.entry(root.clone()).or_default();
            *last = (*last).max(t / 1000);
            *bytes.entry(root.clone()).or_default() += data.len() as u64;
            let Ok(m) = serde_json::from_str::<Msg>(data) else {
                continue;
            };
            let role = m.role.as_deref().or(row_type.as_deref());
            match role {
                Some("user") => *messages.entry(root).or_default() += 1,
                Some("assistant") => {
                    let reported = m.reported_cost();
                    let empty_tokens = Tokens::default();
                    let tk = m.tokens.as_ref().unwrap_or(&empty_tokens);
                    let u = Usage {
                        input: tk.input,
                        output: tk.output + tk.reasoning,
                        cache_read: tk.cache.read,
                        cache_write: tk.cache.write,
                        cache_write_1h: 0,
                        reasoning: tk.reasoning,
                    };
                    if u.is_zero() && reported.unwrap_or(0.0) == 0.0 {
                        continue;
                    }
                    let model = m.model_name().unwrap_or("unknown").to_string();
                    msg_usage_by_sid.entry(sid.clone()).or_default().add(&u);
                    *msg_cost_by_sid.entry(sid.clone()).or_default() += reported.unwrap_or(0.0);
                    last_model_by_sid
                        .insert(sid, (model.clone(), m.provider_name().map(str::to_string)));
                    let e = buckets
                        .entry(root)
                        .or_default()
                        .entry((local_day(t / 1000), model, reported.is_some()))
                        .or_default();
                    e.0.add(&u);
                    e.1 += reported.unwrap_or(0.0);
                }
                _ => {}
            }
        }
    }

    // Reconcile session-level overhead calls (auto-compaction, title generation)
    // that OpenCode records in session_v2 totals without an assistant message row.
    for r in &rows {
        let Some(tot) = r.totals else {
            continue;
        };
        let mu = msg_usage_by_sid.get(&r.id).copied().unwrap_or_default();
        let mc = msg_cost_by_sid.get(&r.id).copied().unwrap_or(0.0);
        let tot_out_plain = tot.output.saturating_sub(tot.reasoning);
        let msg_out_plain = mu.output.saturating_sub(mu.reasoning);
        let d_out_plain = tot_out_plain.saturating_sub(msg_out_plain);
        let d_reas = tot.reasoning.saturating_sub(mu.reasoning);
        let delta = Usage {
            input: tot.input.saturating_sub(mu.input),
            output: d_out_plain + d_reas,
            cache_read: tot.cache_read.saturating_sub(mu.cache_read),
            cache_write: tot.cache_write.saturating_sub(mu.cache_write),
            cache_write_1h: 0,
            reasoning: d_reas,
        };
        let d_cost = (r.cost - mc).max(0.0);
        if delta.is_zero() && d_cost <= 1e-9 {
            continue;
        }
        let (model, provider) = r
            .model
            .clone()
            .or_else(|| last_model_by_sid.get(&r.id).cloned())
            .unwrap_or_else(|| ("unknown".to_string(), None));
        let has_reported = d_cost > 1e-9 || is_free_opencode(provider.as_deref(), Some(&model));
        let day = local_day(r.updated.max(r.created));
        let e = buckets
            .entry(root_of(&r.id))
            .or_default()
            .entry((day, model, has_reported))
            .or_default();
        e.0.add(&delta);
        e.1 += d_cost;
    }
    let part_sql = if v2 {
        "SELECT session_id, SUM(LENGTH(data)) FROM session_part GROUP BY session_id"
    } else {
        "SELECT session_id, SUM(LENGTH(data)) FROM part GROUP BY session_id"
    };
    if let Ok(mut st) = c.prepare(part_sql) {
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
            .map(|((day, model, has_reported), (usage, cost))| Bucket {
                day,
                model,
                usage,
                reported_cost: has_reported.then_some(cost),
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
            updated: latest
                .get(&r.id)
                .copied()
                .unwrap_or(r.updated.max(r.created)),
            bytes: bytes.get(&r.id).copied().unwrap_or(0),
            paths: Vec::new(),
            buckets: b,
            tracks_tokens: true,
            messages: messages.get(&r.id).copied().unwrap_or(0),
            db: Some(crate::model::DbRef::OpenCode {
                database: db.to_owned(),
            }),
        });
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::scan_db;
    use rusqlite::Connection;

    #[test]
    fn scans_v1_and_v2_schemas() {
        let dir = std::env::temp_dir().join(format!("al-opencode-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let v1 = dir.join("v1.db");
        let c1 = Connection::open(&v1).unwrap();
        c1.execute_batch(
            "CREATE TABLE session (id TEXT PRIMARY KEY, parent_id TEXT, directory TEXT, title TEXT, time_created INTEGER, time_updated INTEGER);
             CREATE TABLE message (session_id TEXT, time_created INTEGER, data TEXT);
             CREATE TABLE part (session_id TEXT, data TEXT);
             INSERT INTO session VALUES ('s1', NULL, '/tmp/proj', 'Fix bug', 1792908364000, 1792909154000);
             INSERT INTO session VALUES ('s2', 's1', '/tmp/proj', 'Subagent', 1792908400000, 1792909500000);
             INSERT INTO message VALUES ('s1', 1792908365000, '{\"role\":\"user\"}');
             INSERT INTO message VALUES ('s2', 1792908405000, '{\"role\":\"assistant\",\"cost\":0.25,\"modelID\":\"claude-sonnet-4\",\"tokens\":{\"input\":100,\"output\":50,\"reasoning\":10,\"cache\":{\"read\":20,\"write\":5}}}');
             INSERT INTO part VALUES ('s1', 'hello');",
        ).unwrap();
        drop(c1);

        let s1 = scan_db(&v1).unwrap();
        assert_eq!(s1.len(), 1);
        assert_eq!(s1[0].messages, 1);
        assert_eq!(s1[0].buckets.len(), 1);
        assert_eq!(s1[0].buckets[0].model, "claude-sonnet-4");
        assert_eq!(s1[0].buckets[0].usage.input, 100);
        assert_eq!(s1[0].buckets[0].usage.output, 60);
        assert_eq!(s1[0].buckets[0].reported_cost, Some(0.25));

        let v2 = dir.join("v2.db");
        let c2 = Connection::open(&v2).unwrap();
        c2.execute_batch(
            "CREATE TABLE session_v2 (id TEXT PRIMARY KEY, parent_id TEXT, directory TEXT, title TEXT, time_created INTEGER, time_updated INTEGER);
             CREATE TABLE session_message (id TEXT PRIMARY KEY, session_id TEXT, type TEXT, time_created INTEGER, data TEXT);
             CREATE TABLE session_part (id TEXT PRIMARY KEY, session_id TEXT, data TEXT);
             INSERT INTO session_v2 VALUES ('s1', NULL, '/tmp/proj2', '', 1792908364000, 1792909154000);
             INSERT INTO session_v2 VALUES ('s2', 's1', '/tmp/proj2', 'Child', 1792908400000, 1792909500000);
             INSERT INTO session_message VALUES ('m1', 's1', 'user', 1792908365000, '{}');
             INSERT INTO session_message VALUES ('m2', 's2', 'assistant', 1792908405000, '{\"cost\":0,\"model\":{\"id\":\"deepseek-v4.1-flash-free\",\"providerID\":\"opencode\"},\"tokens\":{\"input\":200,\"output\":40,\"reasoning\":5,\"cache\":{\"read\":1000,\"write\":0}}}');
             INSERT INTO session_part VALUES ('p1', 's1', 'world');",
        ).unwrap();
        drop(c2);

        let s2 = scan_db(&v2).unwrap();
        assert_eq!(s2.len(), 1);
        assert_eq!(s2[0].updated, 1792909500);
        assert_eq!(s2[0].title, "Untitled session");
        assert_eq!(s2[0].messages, 1);
        assert_eq!(s2[0].buckets.len(), 1);
        assert_eq!(s2[0].buckets[0].model, "deepseek-v4.1-flash-free");
        assert_eq!(s2[0].buckets[0].usage.input, 200);
        assert_eq!(s2[0].buckets[0].usage.output, 45);
        assert_eq!(s2[0].buckets[0].usage.cache_read, 1000);
        assert_eq!(s2[0].buckets[0].reported_cost, Some(0.0));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn splits_reported_and_missing_cost_and_preserves_free_usage() {
        let db =
            std::env::temp_dir().join(format!("ledger-opencode-test-{}.db", std::process::id()));
        {
            let c = Connection::open(&db).unwrap();
            c.execute_batch(
                "CREATE TABLE session (id TEXT, parent_id TEXT, directory TEXT, title TEXT, time_created INTEGER, time_updated INTEGER);
                 CREATE TABLE message (session_id TEXT, time_created INTEGER, data TEXT);
                 INSERT INTO session VALUES ('s', NULL, '', 'Test', 1765210000000, 1765210000000);
                 INSERT INTO session VALUES ('child', 's', '', 'Agent', 1765210000000, 1765210000000);",
            ).unwrap();
            for (id, msg) in [
                (
                    "s",
                    r#"{"role":"assistant","providerID":"opencode","modelID":"example-free","cost":0,"tokens":{"input":100}}"#,
                ),
                (
                    "s",
                    r#"{"role":"assistant","providerID":"openai","modelID":"gpt-5","cost":0.02,"tokens":{"input":200,"output":20,"reasoning":5}}"#,
                ),
                (
                    "child",
                    r#"{"role":"assistant","providerID":"openai","modelID":"gpt-5","cost":0,"tokens":{"input":300}}"#,
                ),
                (
                    "child",
                    r#"{"role":"assistant","modelID":"gpt-5","cost":0.03}"#,
                ),
            ] {
                c.execute(
                    "INSERT INTO message VALUES (?1, 1765210000000, ?2)",
                    [id, msg],
                )
                .unwrap();
            }
        }
        let sessions = scan_db(&db).unwrap();
        std::fs::remove_file(&db).unwrap();
        assert_eq!(sessions.len(), 1);
        let buckets = &sessions[0].buckets;
        let free = buckets.iter().find(|b| b.model == "example-free").unwrap();
        assert_eq!(free.reported_cost, Some(0.0));
        assert_eq!(free.usage.input, 100);
        let estimated = buckets.iter().find(|b| b.reported_cost.is_none()).unwrap();
        assert_eq!(estimated.usage.input, 300);
        let reported = buckets
            .iter()
            .find(|b| b.model == "gpt-5" && b.reported_cost.is_some())
            .unwrap();
        assert_eq!(reported.reported_cost, Some(0.05));
        assert_eq!(reported.usage.output, 25);
    }

    #[test]
    fn reconciles_session_v2_compaction_and_title_overhead() {
        let db = std::env::temp_dir().join(format!(
            "ledger-opencode-overhead-{}.db",
            std::process::id()
        ));
        let _ = std::fs::remove_file(&db);
        {
            let c = Connection::open(&db).unwrap();
            c.execute_batch(
                "CREATE TABLE session_v2 (
                    id TEXT PRIMARY KEY, parent_id TEXT, directory TEXT, title TEXT,
                    time_created INTEGER, time_updated INTEGER,
                    cost REAL, tokens_input INTEGER, tokens_output INTEGER,
                    tokens_reasoning INTEGER, tokens_cache_read INTEGER,
                    tokens_cache_write INTEGER, model TEXT
                 );
                 CREATE TABLE session_message (id TEXT PRIMARY KEY, session_id TEXT, type TEXT, time_created INTEGER, data TEXT);
                 CREATE TABLE session_part (id TEXT PRIMARY KEY, session_id TEXT, data TEXT);
                 INSERT INTO session_v2 VALUES (
                    's1', NULL, '/tmp/p', 'Work', 1797500000000, 1797500100000,
                    0.0, 1500, 120, 30, 5000, 0,
                    '{\"id\":\"deepseek-v4.1-flash-free\",\"providerID\":\"opencode\"}'
                 );
                 INSERT INTO session_message VALUES ('m1', 's1', 'user', 1797500001000, '{}');
                 INSERT INTO session_message VALUES ('m2', 's1', 'assistant', 1797500005000,
                    '{\"cost\":0,\"model\":{\"id\":\"deepseek-v4.1-flash-free\",\"providerID\":\"opencode\"},\"tokens\":{\"input\":1000,\"output\":100,\"reasoning\":20,\"cache\":{\"read\":4000,\"write\":0}}}'
                 );",
            )
            .unwrap();
        }
        let sessions = scan_db(&db).unwrap();
        let _ = std::fs::remove_file(&db);
        assert_eq!(sessions.len(), 1);
        assert_eq!(sessions[0].buckets.len(), 1);
        let b = &sessions[0].buckets[0];
        assert_eq!(b.usage.input, 1500);
        assert_eq!(b.usage.output, 150); // 120 plain + 30 reasoning
        assert_eq!(b.usage.reasoning, 30);
        assert_eq!(b.usage.cache_read, 5000);
        assert_eq!(b.reported_cost, Some(0.0));
    }
}
