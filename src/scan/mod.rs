//! Reads every agent's local history into `Session`s.
//!
//! File-based logs (Claude Code, Codex, Gemini CLI) are parsed in parallel and
//! remembered by size and modified time, so a second launch only re-reads the
//! files that changed. Database-backed tools (OpenCode, Antigravity) are small
//! and are queried directly each time.

pub mod antigravity;
pub mod claude;
pub mod codex;
pub mod freebuff;
pub mod gemini;
pub mod opencode;
pub mod proto;

use crate::model::{Provider, Session};
use crate::pricing::Pricing;
use crate::store;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeSet, HashMap};
use std::fs;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::OnceLock;
use std::time::Instant;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Stamp {
    pub size: u64,
    pub mtime: i64,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Claude,
    Codex,
    Gemini,
}

pub struct Job {
    /// The main log file; also the cache key.
    pub key: PathBuf,
    /// Every log that belongs to the session (Claude subagents live beside it).
    pub files: Vec<PathBuf>,
    pub stamp: Stamp,
    pub kind: Kind,
}

pub struct ScanResult {
    pub sessions: Vec<Session>,
    pub pricing: Pricing,
    pub millis: u64,
    pub parsed: usize,
    pub cached: usize,
    pub notes: Vec<String>,
}

#[cfg(target_os = "windows")]
pub fn home() -> PathBuf {
    std::env::var_os("USERPROFILE")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
}

#[cfg(target_os = "linux")]
pub fn home() -> PathBuf {
    std::env::home_dir().unwrap_or_else(|| PathBuf::from("."))
}

fn agent_home(variable: &str, fallback: PathBuf) -> PathBuf {
    std::env::var_os(variable)
        .filter(|value| !value.is_empty())
        .and_then(|value| std::path::absolute(value).ok())
        .unwrap_or(fallback)
}

pub const SOURCES: &str = "sources.json";
pub fn source(key: &str) -> Option<PathBuf> {
    let map = store::read_json::<HashMap<String, String>>(SOURCES)?;
    map.get(key).map(PathBuf::from).filter(|p| p.is_absolute())
}
pub fn source_file() -> std::io::Result<PathBuf> {
    let path = store::file_path(SOURCES);
    if !path.exists() {
        fs::create_dir_all(path.parent().unwrap())?;
        let file = fs::File::create_new(&path)?;
        serde_json::to_writer_pretty(
            file,
            &serde_json::json!({
                "claude_home":"","codex_home":"","gemini_home":"","antigravity_home":"",
                "antigravity_cli_home":"","opencode_db":"","freebuff_projects":"","t3_home":""
            }),
        )?;
    }
    Ok(path)
}
fn valid_id(id: &str) -> bool {
    let mut parts = Path::new(id).components();
    matches!(parts.next(),Some(std::path::Component::Normal(name)) if name==id)
        && parts.next().is_none()
        && !id.contains(['\\', '/', ':'])
}
fn gemini_dir(home: &Path) -> PathBuf {
    let home = agent_home("GEMINI_CLI_HOME", home.to_path_buf());
    source("gemini_home").unwrap_or_else(|| home.join(".gemini"))
}

pub fn stamp_of(files: &[PathBuf]) -> Stamp {
    let mut st = Stamp { size: 0, mtime: 0 };
    for f in files {
        if let Ok(m) = fs::metadata(f) {
            st.size += m.len();
            if let Ok(t) = m.modified() {
                st.mtime = st.mtime.max(crate::time::system_time(t));
            }
        }
    }
    st
}

pub fn file_size(p: &Path) -> u64 {
    fs::metadata(p).map(|m| m.len()).unwrap_or(0)
}

pub fn dir_size(p: &Path) -> u64 {
    let Ok(rd) = fs::read_dir(p) else { return 0 };
    rd.flatten()
        .map(|e| match e.file_type() {
            Ok(t) if t.is_dir() => dir_size(&e.path()),
            Ok(_) => e.metadata().map(|m| m.len()).unwrap_or(0),
            Err(_) => 0,
        })
        .sum()
}

/// Every file under `dir` (recursively) whose name ends with `ext`.
pub fn walk(dir: &Path, ext: &str, out: &mut Vec<PathBuf>) {
    let Ok(rd) = fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let p = e.path();
        match e.file_type() {
            Ok(t) if t.is_dir() => walk(&p, ext, out),
            Ok(_) if p.to_string_lossy().ends_with(ext) => out.push(p),
            _ => {}
        }
    }
}

/// Calls `f` with each line of a file (`.zst` files are decompressed on the
/// fly). One buffer is reused for the whole file, so even multi-megabyte
/// lines cost a single allocation.
pub fn for_each_line(path: &Path, f: impl FnMut(&str)) {
    let Ok(file) = fs::File::open(path) else {
        return;
    };
    if path
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("zst"))
    {
        let Ok(dec) = ruzstd::decoding::StreamingDecoder::new(file) else {
            return;
        };
        lines_of(BufReader::with_capacity(64 * 1024, dec), f);
    } else {
        lines_of(BufReader::with_capacity(64 * 1024, file), f);
    }
}

fn lines_of(mut r: impl BufRead, mut f: impl FnMut(&str)) {
    let mut buf = Vec::new();
    loop {
        buf.clear();
        match r.read_until(b'\n', &mut buf) {
            Ok(0) | Err(_) => break,
            Ok(_) => {
                if let Ok(s) = std::str::from_utf8(&buf) {
                    let s = s.trim_end();
                    if !s.is_empty() {
                        f(s);
                    }
                }
            }
        }
    }
}

/// A tiny scoped thread pool: runs `f` over `items` on up to 8 threads and
/// returns results in input order.
pub fn par_map<T: Sync, R: Send + Sync>(items: &[T], f: impl Fn(&T) -> R + Sync) -> Vec<R> {
    if items.is_empty() {
        return Vec::new();
    }
    let threads = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(4)
        .min(8)
        .min(items.len());
    let next = AtomicUsize::new(0);
    let slots: Vec<OnceLock<R>> = items.iter().map(|_| OnceLock::new()).collect();
    std::thread::scope(|s| {
        for _ in 0..threads {
            s.spawn(|| loop {
                let i = next.fetch_add(1, Ordering::Relaxed);
                if i >= items.len() {
                    break;
                }
                slots[i].get_or_init(|| f(&items[i]));
            });
        }
    });
    slots.into_iter().filter_map(OnceLock::into_inner).collect()
}

#[derive(Deserialize)]
struct CacheFile {
    version: u32,
    zone: String,
    entries: Vec<CacheEntry>,
}

#[derive(Deserialize)]
struct CacheEntry {
    key: String,
    stamp: Stamp,
    session: Option<Session>,
}

#[derive(Serialize)]
struct CacheFileOut<'a> {
    version: u32,
    zone: String,
    entries: Vec<CacheEntryOut<'a>>,
}

#[derive(Serialize)]
struct CacheEntryOut<'a> {
    key: &'a str,
    stamp: Stamp,
    session: Option<&'a Session>,
}

const CACHE_VERSION: u32 = 6;

pub fn scan_all() -> ScanResult {
    scan_refresh(&[])
}

// A delete must not rely on cached file identities or cached sidecar lists.
pub fn scan_refresh(targets: &[Session]) -> ScanResult {
    let recheck: std::collections::HashSet<_> =
        targets.iter().flat_map(|s| s.paths.iter()).collect();
    let started = Instant::now();
    let home = home();
    let mut notes = Vec::new();
    if store::file_path(SOURCES).exists() {
        match store::read_json::<HashMap<String, String>>(SOURCES) {
            None => notes.push("Invalid sources.json. Using default locations.".into()),
            Some(m) => {
                for (key, value) in m {
                    if !value.is_empty()
                        && (!Path::new(&value).is_absolute() || !Path::new(&value).exists())
                    {
                        notes.push(format!("Check the path for {key} in sources.json"));
                    }
                }
            }
        }
    }

    let mut jobs = Vec::new();
    claude::jobs(&home, &mut jobs);
    codex::jobs(&home, &mut jobs);
    gemini::jobs(&home, &mut jobs);

    let zone = crate::time::zone_key();
    let mut cached: HashMap<String, CacheEntry> = store::read_json::<CacheFile>("cache.json")
        .filter(|c| c.version == CACHE_VERSION && c.zone == zone)
        .map(|c| c.entries.into_iter().map(|e| (e.key.clone(), e)).collect())
        .unwrap_or_default();

    let mut sessions: Vec<Session> = Vec::new();
    // (cache key, stamp, index into `sessions`)
    let mut keys: Vec<(String, Stamp, Option<usize>)> = Vec::new();
    let mut todo: Vec<Job> = Vec::new();
    for job in jobs {
        let key = job.key.to_string_lossy().into_owned();
        match cached.remove(&key) {
            Some(e) if e.stamp == job.stamp && !recheck.contains(&job.key) => {
                let idx = e.session.map(|s| {
                    sessions.push(s);
                    sessions.len() - 1
                });
                keys.push((key, job.stamp, idx));
            }
            _ => todo.push(job),
        }
    }
    drop(cached);
    let from_cache = keys.len();

    // Biggest files first so no thread is left with the one huge log at the end.
    todo.sort_by_key(|j| std::cmp::Reverse(j.stamp.size));
    let parsed = par_map(&todo, |job| match job.kind {
        Kind::Claude => claude::parse(job),
        Kind::Codex => codex::parse(job),
        Kind::Gemini => gemini::parse(job),
    });
    for (job, s) in todo.iter().zip(parsed) {
        let idx = s.map(|s| {
            sessions.push(s);
            sessions.len() - 1
        });
        keys.push((job.key.to_string_lossy().into_owned(), job.stamp, idx));
    }

    let out = CacheFileOut {
        version: CACHE_VERSION,
        zone,
        entries: keys
            .iter()
            .map(|(k, st, i)| CacheEntryOut {
                key: k,
                stamp: *st,
                session: i.map(|i| &sessions[i]),
            })
            .collect(),
    };
    store::write_json("cache.json", &out);
    drop(out);
    drop(keys);

    match opencode::scan(&home) {
        Ok(v) => sessions.extend(v),
        Err(e) => notes.push(format!("OpenCode: {e}")),
    }
    sessions.extend(freebuff::scan(&home));
    antigravity::scan(&home, &mut sessions, &mut notes);
    codex::deduplicate(&mut sessions);
    codex::apply_titles(&home, &mut sessions);

    let models: BTreeSet<&str> = sessions
        .iter()
        .flat_map(|s| s.buckets.iter().map(|b| b.model.as_str()))
        .collect();
    let pricing = Pricing::load(&home, &models);
    drop(models);
    for s in &mut sessions {
        for b in &mut s.buckets {
            b.cost = b
                .reported_cost
                .or_else(|| pricing.cost(&b.model, b.day, &b.usage));
        }
    }

    sessions.sort_by_key(|s| std::cmp::Reverse(s.updated));
    let found: BTreeSet<Provider> = sessions.iter().map(|s| s.provider).collect();
    if found.is_empty() {
        #[cfg(target_os = "windows")]
        notes.push("No agent history found in this Windows profile.".to_string());
        #[cfg(target_os = "linux")]
        notes.push("No agent history found for this user.".to_string());
    }

    ScanResult {
        sessions,
        pricing,
        millis: started.elapsed().as_millis() as u64,
        parsed: todo.len(),
        cached: from_cache,
        notes,
    }
}
