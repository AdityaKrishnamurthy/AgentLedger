//! Antigravity (the app and the CLI), under `~/.gemini/antigravity*`.
//!
//! `conversation_summaries.db` gives titles, folders and step counts. Token
//! usage lives in each conversation's own `conversations/<id>.db`, as
//! protobuf blobs in two tables:
//!
//! * `steps.metadata`: field 1 is the step's timestamp, field 9 its usage.
//! * `gen_metadata.data`: field 1 is a generation, whose field 4 is usage,
//!   field 3 the model enum and field 19 the model id ("gemini-4-hydrogen").
//!
//! A usage message holds: 1 model enum, 2 uncached input, 3 output,
//! 4 cache writes, 5 cache reads, 9 thinking and 10 response output, and
//! string ids in 7, 11 and 12. The same call shows up in both tables, so
//! usage is keyed by those ids and each channel keeps its largest value.

use super::opencode::open_ro;
use super::proto::Msg;
use super::{dir_size, file_size};
use crate::model::{clean_title, norm_folder, Bucket, DbRef, Provider, Session, Usage};
use crate::time::{local_day, parse_iso};
use rusqlite::types::ValueRef;
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

/// A folder Antigravity keeps conversations in.
struct Home {
    dir: PathBuf,
    cli: bool,
    client: &'static str,
}

/// The app's and the CLI's own folders, plus the private homes T3 Code gives
/// the Antigravity agent it drives (`~/.t3/userdata/providers/antigravity/*`).
fn homes(home: &Path) -> Vec<Home> {
    let gem = super::gemini_dir(home);
    let mut v = vec![
        Home {
            dir: super::source("antigravity_home").unwrap_or_else(|| gem.join("antigravity")),
            cli: false,
            client: "Antigravity",
        },
        Home {
            dir: super::source("antigravity_cli_home")
                .unwrap_or_else(|| gem.join("antigravity-cli")),
            cli: true,
            client: "Antigravity CLI",
        },
        Home {
            dir: gem.join("antigravity-ide"),
            cli: false,
            client: "Antigravity",
        },
    ];
    let t3 = super::source("t3_home")
        .unwrap_or_else(|| home.join(".t3"))
        .join("userdata")
        .join("providers")
        .join("antigravity");
    if let Ok(rd) = std::fs::read_dir(t3) {
        for e in rd.flatten() {
            let acp = e.path().join("antigravity-acp");
            if acp.is_dir() {
                v.push(Home {
                    dir: acp,
                    cli: true,
                    client: "T3 Code",
                });
            }
        }
    }
    v
}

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
    #[cfg(target_os = "linux")]
    let path = if path.as_bytes().get(1) == Some(&b':') {
        path
    } else {
        first.strip_prefix("file://").unwrap_or(&first)
    };
    let bytes = path.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Some(b) = std::str::from_utf8(&bytes[i + 1..i + 3])
                .ok()
                .and_then(|hex| u8::from_str_radix(hex, 16).ok())
            {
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

struct Summary {
    title: String,
    preview: String,
    steps: u32,
    modified: i64,
    folder: String,
    cli: bool,
    client: &'static str,
    dbs: Vec<PathBuf>,
}

impl Summary {
    fn empty(h: &Home, modified: i64) -> Summary {
        Summary {
            title: String::new(),
            preview: String::new(),
            steps: 0,
            modified,
            folder: String::new(),
            cli: h.cli,
            client: h.client,
            dbs: Vec::new(),
        }
    }
}

/// T3 Code writes `<id>.meta` (JSON) beside each conversation, naming its folder.
fn meta_cwd(p: &Path) -> Option<String> {
    let v: serde_json::Value = serde_json::from_slice(&std::fs::read(p).ok()?).ok()?;
    v.get("cwd")?.as_str().map(norm_folder)
}

/// One model call.
struct Call {
    ts: i64,
    model: u64,
    model_name: Option<String>,
    usage: Usage,
}

fn usage_of(u: &Msg) -> Usage {
    let output = u.int(3).max(u.int(9) + u.int(10));
    Usage {
        input: u.int(2),
        output,
        cache_read: u.int(5),
        cache_write: u.int(4),
        cache_write_1h: 0,
        reasoning: u.int(9).min(output),
    }
}

fn call_key(u: &Msg) -> Option<String> {
    [11, 12, 7]
        .iter()
        .find_map(|&k| u.text(k).map(|t| format!("{k}:{t}")))
}

fn timestamp(m: &Msg) -> i64 {
    m.msg(1).map_or(0, |t| t.int(1) as i64)
}

fn merge_max(a: &mut Usage, b: &Usage) {
    a.input = a.input.max(b.input);
    a.output = a.output.max(b.output);
    a.cache_read = a.cache_read.max(b.cache_read);
    a.cache_write = a.cache_write.max(b.cache_write);
    a.reasoning = a.reasoning.max(b.reasoning);
}

fn usage_sig(u: &Usage) -> (u64, u64, u64, u64, u64) {
    (u.input, u.output, u.cache_read, u.cache_write, u.reasoning)
}

#[derive(Default)]
struct Calls {
    by_key: HashMap<String, Call>,
    /// Unkeyed calls seen in `steps.metadata`, indexed by usage tuple so the
    /// matching unkeyed entry in `gen_metadata` enriches it instead of doubling it.
    unkeyed_steps: HashMap<(u64, u64, u64, u64, u64), Vec<String>>,
    names: HashMap<u64, String>,
    anon: u32,
}

impl Calls {
    fn add(&mut self, key: Option<String>, call: Call, from_gen: bool) {
        let key = match key {
            Some(k) => k,
            None => {
                let sig = usage_sig(&call.usage);
                if from_gen {
                    if let Some(existing) = self.unkeyed_steps.get_mut(&sig).and_then(Vec::pop) {
                        existing
                    } else {
                        self.anon += 1;
                        format!("#{}", self.anon)
                    }
                } else {
                    self.anon += 1;
                    let k = format!("#{}", self.anon);
                    self.unkeyed_steps.entry(sig).or_default().push(k.clone());
                    k
                }
            }
        };
        match self.by_key.get_mut(&key) {
            Some(e) => {
                merge_max(&mut e.usage, &call.usage);
                if e.ts == 0 {
                    e.ts = call.ts;
                }
                if e.model == 0 {
                    e.model = call.model;
                }
                if e.model_name.is_none() {
                    e.model_name = call.model_name;
                }
            }
            None => {
                self.by_key.insert(key, call);
            }
        }
    }

    fn name(&mut self, model: u64, id: Option<&str>) {
        if let (true, Some(id)) = (model != 0, id) {
            self.names.entry(model).or_insert_with(|| id.to_string());
        }
    }

    /// Reads every model call in one conversation database.
    fn read(&mut self, db: &Path) -> rusqlite::Result<()> {
        let c = open_ro(db)?;

        // Step timestamps by index, so generations can borrow them.
        let mut step_ts: BTreeMap<i64, i64> = BTreeMap::new();
        {
            let mut st = c.prepare("SELECT idx, metadata FROM steps WHERE metadata IS NOT NULL")?;
            let mut q = st.query([])?;
            while let Some(r) = q.next()? {
                let idx: i64 = r.get(0)?;
                let ValueRef::Blob(b) = r.get_ref(1)? else {
                    continue;
                };
                let Some(m) = Msg::parse(b) else { continue };
                let ts = timestamp(&m);
                if ts > 0 {
                    step_ts.insert(idx, ts);
                }
                for ub in m.all_bytes(9) {
                    let Some(u) = Msg::parse(ub) else { continue };
                    let usage = usage_of(&u);
                    if !usage.is_zero() {
                        self.add(
                            call_key(&u),
                            Call {
                                ts,
                                model: u.int(1),
                                model_name: None,
                                usage,
                            },
                            false,
                        );
                    }
                }
            }
        }

        let mut st = c.prepare("SELECT idx, data FROM gen_metadata WHERE data IS NOT NULL")?;
        let mut q = st.query([])?;
        while let Some(r) = q.next()? {
            let idx: i64 = r.get(0)?;
            let ValueRef::Blob(b) = r.get_ref(1)? else {
                continue;
            };
            let Some(top) = Msg::parse(b) else { continue };
            let Some(g) = top.msg(1) else { continue };
            let ts = step_ts.range(..=idx).next_back().map_or(0, |(_, t)| *t);
            let gen_model = g.int(3);
            self.name(gen_model, g.text(19));
            for ub in g.all_bytes(4) {
                let Some(u) = Msg::parse(ub) else { continue };
                let model = if u.int(1) != 0 { u.int(1) } else { gen_model };
                // The generation's model name labels its own enum, not any
                // auxiliary usage entry returned alongside it.
                let model_name = (model == gen_model)
                    .then(|| g.text(19).map(str::to_owned))
                    .flatten();
                let usage = usage_of(&u);
                if !usage.is_zero() {
                    self.add(
                        call_key(&u),
                        Call {
                            ts,
                            model,
                            model_name,
                            usage,
                        },
                        true,
                    );
                }
            }
        }
        Ok(())
    }
}

pub fn scan(home: &Path, out: &mut Vec<Session>, notes: &mut Vec<String>) {
    let homes = homes(home);
    let mut found: BTreeMap<String, Summary> = BTreeMap::new();

    for h in &homes {
        let db = h.dir.join("conversation_summaries.db");
        if !db.exists() {
            continue;
        }
        let res = open_ro(&db).and_then(|c| {
            let mut st = c.prepare(
                "SELECT conversation_id, title, preview, step_count, last_modified_time, \
                 workspace_uris, source FROM conversation_summaries",
            )?;
            let mut q = st.query([])?;
            while let Some(r) = q.next()? {
                let id = text(r.get_ref(0)?);
                if !super::valid_id(&id) {
                    continue;
                }
                let e = found.entry(id).or_insert_with(|| Summary::empty(h, 0));
                e.dbs.push(db.clone());
                let modified = parse_iso(&text(r.get_ref(4)?)).unwrap_or(0);
                if modified >= e.modified {
                    e.modified = modified;
                    e.title = text(r.get_ref(1)?);
                    e.preview = text(r.get_ref(2)?);
                    e.steps = r.get::<_, Option<i64>>(3)?.unwrap_or(0).max(0) as u32;
                    e.folder = first_workspace(&text(r.get_ref(5)?));
                    let source = text(r.get_ref(6)?);
                    if !source.is_empty() && e.client != "T3 Code" {
                        e.cli = source.to_ascii_uppercase().contains("CLI");
                        e.client = if e.cli {
                            "Antigravity CLI"
                        } else {
                            "Antigravity"
                        };
                    }
                }
            }
            Ok(())
        });
        if let Err(e) = res {
            notes.push(format!("Antigravity ({}): {e}", h.dir.display()));
        }
    }

    // Conversations with a database but no summary row still count.
    for h in &homes {
        let Ok(rd) = std::fs::read_dir(h.dir.join("conversations")) else {
            continue;
        };
        for e in rd.flatten() {
            let p = e.path();
            if p.extension().is_none_or(|x| x != "db") {
                continue;
            }
            if let Some(id) = p.file_stem().and_then(|s| s.to_str()) {
                let modified = e
                    .metadata()
                    .ok()
                    .and_then(|m| m.modified().ok())
                    .map_or(0, crate::time::system_time);
                let e = found
                    .entry(id.to_string())
                    .or_insert_with(|| Summary::empty(h, modified));
                if e.folder.is_empty() {
                    if let Some(cwd) = meta_cwd(&p.with_extension("meta")) {
                        e.folder = cwd;
                    }
                }
            }
        }
    }

    for (id, s) in found {
        // The app and the CLI share conversation ids, and either one's folder
        // can hold the files, so look in all of them.
        let mut paths = Vec::new();
        let mut bytes = 0;
        let mut calls = Calls::default();
        for h in &homes {
            let b = &h.dir;
            let conv = b.join("conversations").join(format!("{id}.db"));
            if conv.exists() {
                if let Err(e) = calls.read(&conv) {
                    notes.push(format!("Antigravity conversation {id}: {e}"));
                }
            }
            for f in [
                conv,
                b.join("conversations").join(format!("{id}.db-wal")),
                b.join("conversations").join(format!("{id}.db-shm")),
                b.join("conversations").join(format!("{id}.meta")),
                b.join("annotations").join(format!("{id}.pbtxt")),
                b.join("brain").join(&id),
            ] {
                if f.is_dir() {
                    bytes += dir_size(&f);
                    paths.push(f);
                } else if f.exists() {
                    bytes += file_size(&f);
                    paths.push(f);
                }
            }
        }
        if paths.is_empty() && s.steps == 0 {
            continue;
        }

        let mut started = i64::MAX;
        let mut updated = s.modified;
        let mut per: HashMap<(i32, String), Usage> = HashMap::new();
        let n_calls = calls.by_key.len() as u32;
        let sole_model = (calls.names.len() == 1)
            .then(|| calls.names.values().next().cloned())
            .flatten();
        for c in calls.by_key.into_values() {
            let ts = if c.ts > 0 { c.ts } else { s.modified };
            started = started.min(ts);
            updated = updated.max(ts);
            let model = c
                .model_name
                .or_else(|| calls.names.get(&c.model).cloned())
                .or_else(|| (c.model == 0).then(|| sole_model.clone()).flatten())
                .unwrap_or_else(|| {
                    if c.model == 0 {
                        "unknown Antigravity model".to_string()
                    } else {
                        format!("Antigravity model #{}", c.model)
                    }
                });
            per.entry((local_day(ts), model)).or_default().add(&c.usage);
        }
        if updated <= 0 {
            // The summary had no time and there were no calls: use the files'.
            updated = paths.iter().filter_map(|p| mtime(p)).max().unwrap_or(0);
        }
        if started == i64::MAX || started <= 0 {
            started = updated;
        }
        let mut buckets: Vec<Bucket> = per
            .into_iter()
            .map(|((day, model), usage)| Bucket {
                day,
                model,
                usage,
                reported_cost: None,
                cost: None,
            })
            .collect();
        buckets.sort_by(|a, b| a.day.cmp(&b.day).then_with(|| a.model.cmp(&b.model)));

        let title = if !s.title.trim().is_empty() {
            clean_title(&s.title, 140)
        } else if !s.preview.trim().is_empty() {
            clean_title(&s.preview, 140)
        } else {
            "Untitled conversation".to_string()
        };
        let provider = if s.cli {
            Provider::AntigravityCli
        } else {
            Provider::Antigravity
        };
        let client = s.client;
        out.push(Session {
            provider,
            client: client.to_string(),
            id,
            title,
            folder: s.folder,
            started,
            updated,
            bytes,
            paths,
            buckets,
            tracks_tokens: true,
            messages: if s.steps > 0 { s.steps } else { n_calls },
            db: if s.dbs.is_empty() {
                None
            } else {
                Some(DbRef::Antigravity { summaries: s.dbs })
            },
        });
    }
}

/// Removes a conversation's summary rows, so Antigravity stops listing it.
pub fn forget(id: &str, summaries: &[PathBuf]) -> Result<(), String> {
    for db in summaries {
        let c = rusqlite::Connection::open(db).map_err(|e| e.to_string())?;
        c.busy_timeout(std::time::Duration::from_secs(3))
            .map_err(|e| e.to_string())?;
        c.execute(
            "DELETE FROM conversation_summaries WHERE conversation_id = ?1",
            [id],
        )
        .map_err(|e| {
            format!("Antigravity's index is busy ({e}). Close Antigravity and try again.")
        })?;
        // Optional tables: not every version has them.
        let _ = c.execute(
            "DELETE FROM conversation_parents WHERE conversation_id = ?1",
            [id],
        );
        let _ = c.execute(
            "DELETE FROM conversations_fts WHERE conversation_id = ?1",
            [id],
        );
    }
    Ok(())
}

fn mtime(p: &Path) -> Option<i64> {
    let t = std::fs::metadata(p).ok()?.modified().ok()?;
    Some(t.duration_since(std::time::UNIX_EPOCH).ok()?.as_secs() as i64)
}

#[cfg(test)]
mod tests {
    #[cfg(target_os = "linux")]
    #[test]
    fn decodes_linux_workspace_uris() {
        assert_eq!(
            super::first_workspace(r#"["file:///home/me/My%20App"]"#),
            "/home/me/My App"
        );
        assert_eq!(
            super::first_workspace(r#"["file:///home/%🦀"]"#),
            "/home/%🦀"
        );
    }

    #[test]
    fn decodes_workspace_uris() {
        assert_eq!(
            super::first_workspace(r#"["file:///C:/ADITYA%20K/DOCS/Dev/InterviewIQ"]"#),
            "C:\\ADITYA K\\DOCS\\Dev\\InterviewIQ"
        );
    }

    #[test]
    fn forget_removes_only_that_conversation() {
        let dir = std::env::temp_dir().join(format!("al-forget-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let db = dir.join("conversation_summaries.db");
        let c = rusqlite::Connection::open(&db).unwrap();
        c.execute_batch(
            "CREATE TABLE conversation_summaries (conversation_id text, title text);
             INSERT INTO conversation_summaries VALUES ('a', 'keep'), ('b', 'drop');",
        )
        .unwrap();
        drop(c);
        super::forget("b", std::slice::from_ref(&db)).unwrap();
        let c = rusqlite::Connection::open(&db).unwrap();
        let left: Vec<String> = c
            .prepare("SELECT conversation_id FROM conversation_summaries")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .map(|r| r.unwrap())
            .collect();
        drop(c);
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(left, vec!["a".to_string()]);
    }

    #[test]
    fn usage_takes_the_larger_output_and_caps_reasoning() {
        // {2: 100, 3: 5, 5: 900, 9: 40, 10: 20}
        let b = [0x10, 100, 0x18, 5, 0x28, 0x84, 0x07, 0x48, 40, 0x50, 20];
        let m = super::Msg::parse(&b).unwrap();
        let u = super::usage_of(&m);
        assert_eq!(
            (u.input, u.output, u.cache_read, u.reasoning),
            (100, 60, 900, 40)
        );
    }

    #[test]
    fn deduplicates_unkeyed_steps_against_gen_metadata() {
        let mut calls = super::Calls::default();
        let u = crate::model::Usage {
            input: 29_783,
            output: 646,
            cache_read: 0,
            cache_write: 0,
            cache_write_1h: 0,
            reasoning: 503,
        };
        calls.add(
            None,
            super::Call {
                ts: 1_790_000_000,
                model: 0,
                model_name: None,
                usage: u,
            },
            false,
        );
        calls.add(
            None,
            super::Call {
                ts: 0,
                model: 326,
                model_name: Some("gemini-3.8-flash-n".to_string()),
                usage: u,
            },
            true,
        );
        assert_eq!(calls.by_key.len(), 1);
        let only = calls.by_key.values().next().unwrap();
        assert_eq!(only.ts, 1_790_000_000);
        assert_eq!(only.model, 326);
        assert_eq!(only.model_name.as_deref(), Some("gemini-3.8-flash-n"));
    }
}
