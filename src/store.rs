//! The app's own small files in %LOCALAPPDATA%\AgentLedger: the scan cache,
//! UI settings and optional price overrides.

use serde::de::DeserializeOwned;
use serde::Serialize;
use std::fs;
use std::path::PathBuf;

pub fn dir() -> PathBuf {
    let base = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| crate::scan::home().join("AppData").join("Local"));
    base.join("AgentLedger")
}

pub fn read_json<T: DeserializeOwned>(name: &str) -> Option<T> {
    let text = fs::read_to_string(dir().join(name)).ok()?;
    serde_json::from_str(&text).ok()
}

/// Writes through a temp file so a crash never leaves half a cache behind.
pub fn write_json<T: Serialize>(name: &str, value: &T) {
    let d = dir();
    if fs::create_dir_all(&d).is_err() {
        return;
    }
    let tmp = d.join(format!("{name}.tmp"));
    let Ok(file) = fs::File::create(&tmp) else { return };
    let mut w = std::io::BufWriter::new(file);
    if serde_json::to_writer(&mut w, value).is_ok() && std::io::Write::flush(&mut w).is_ok() {
        drop(w);
        let _ = fs::rename(&tmp, d.join(name));
    } else {
        drop(w);
        let _ = fs::remove_file(&tmp);
    }
}
