//! The app's own small files: the scan cache,
//! UI settings and optional price overrides.

use serde::de::DeserializeOwned;
use serde::Serialize;
use std::fs;
use std::path::PathBuf;

#[cfg(target_os = "linux")]
use std::path::Path;

#[cfg(target_os = "windows")]
pub fn dir() -> PathBuf {
    let base = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| crate::scan::home().join("AppData").join("Local"));
    base.join("AgentLedger")
}

#[cfg(target_os = "linux")]
pub(crate) fn xdg_home(variable: &str, home: &Path, suffix: &str) -> PathBuf {
    std::env::var_os(variable)
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .unwrap_or_else(|| home.join(suffix))
}

#[cfg(target_os = "linux")]
fn file_dir(name: &str) -> PathBuf {
    let home = crate::scan::home();
    let base = if name == "cache.json" {
        xdg_home("XDG_CACHE_HOME", &home, ".cache")
    } else {
        xdg_home("XDG_CONFIG_HOME", &home, ".config")
    };
    base.join("agent-ledger")
}

#[cfg(target_os = "windows")]
fn file_dir(_name: &str) -> PathBuf {
    dir()
}

pub(crate) fn file_path(name: &str) -> PathBuf {
    file_dir(name).join(name)
}

pub fn read_json<T: DeserializeOwned>(name: &str) -> Option<T> {
    let text = fs::read_to_string(file_path(name)).ok()?;
    serde_json::from_str(&text).ok()
}

/// Writes through a temp file so a crash never leaves half a cache behind.
#[cfg(target_os = "windows")]
pub fn write_json<T: Serialize>(name: &str, value: &T) {
    let d = dir();
    if fs::create_dir_all(&d).is_err() {
        return;
    }
    let tmp = d.join(format!("{name}.{}.tmp", std::process::id()));
    let Ok(file) = fs::File::create(&tmp) else {
        return;
    };
    let mut w = std::io::BufWriter::new(file);
    if serde_json::to_writer(&mut w, value).is_ok() && std::io::Write::flush(&mut w).is_ok() {
        drop(w);
        if let Err(error) = fs::rename(&tmp, d.join(name)) {
            eprintln!("Couldn't save {name}: {error}");
        }
    } else {
        drop(w);
        if let Err(error) = fs::remove_file(&tmp) {
            eprintln!("Couldn't remove temp file {}: {error}", tmp.display());
        }
    }
}

#[cfg(target_os = "linux")]
pub fn write_json<T: Serialize>(name: &str, value: &T) {
    use std::io::Write;

    let dir = file_dir(name);
    let result = (|| -> std::io::Result<()> {
        fs::create_dir_all(&dir)?;
        let mut file = tempfile::NamedTempFile::new_in(&dir)?;
        let mut writer = std::io::BufWriter::new(file.as_file_mut());
        serde_json::to_writer(&mut writer, value)?;
        writer.flush()?;
        drop(writer);
        file.persist(dir.join(name))?;
        Ok(())
    })();
    if let Err(error) = result {
        eprintln!("Couldn't save {name}: {error}");
    }
}
