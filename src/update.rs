//! Self-update against GitHub Releases (`AdityaKrishnamurthy/AgentLedger`).
//! Uses the OS TLS stack (`curl` on Linux, PowerShell `WebClient` on Windows)
//! so no extra TLS crate is needed, verifies downloads against `SHA256SUMS.txt`
//! using RustCrypto, and installs + restarts from
//! inside the running app.

use serde::Deserialize;
use std::fs;
use std::path::Path;
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

const RELEASES_API: &str =
    "https://api.github.com/repos/AdityaKrishnamurthy/AgentLedger/releases/latest";

/// Best-effort removal of update staging files; failures are logged, not fatal.
fn cleanup_dir(path: &Path) {
    if let Err(error) = fs::remove_dir_all(path) {
        eprintln!(
            "Couldn't remove update staging dir {}: {error}",
            path.display()
        );
    }
}

#[cfg(target_os = "windows")]
fn cleanup_file(path: &Path) {
    if let Err(error) = fs::remove_file(path) {
        eprintln!("Couldn't remove {}: {error}", path.display());
    }
}

#[derive(Clone, Debug)]
pub struct ReleaseInfo {
    pub version: String,
    pub asset_name: String,
    pub asset_url: String,
    pub asset_size: u64,
    pub sums_url: String,
    #[cfg_attr(
        target_os = "linux",
        allow(dead_code, reason = "Used by Windows installer self-update.")
    )]
    pub is_windows_installer: bool,
}

#[derive(Clone, Debug)]
pub enum UpdateStatus {
    Idle,
    Checking,
    UpToDate(String),
    Available(ReleaseInfo),
    Downloading {
        version: String,
        downloaded: u64,
        total: u64,
        phase: &'static str,
    },
    Error(String),
    Restarting,
}

#[derive(Clone)]
pub struct UpdateHandle {
    state: Arc<Mutex<UpdateStatus>>,
    cancel: Arc<AtomicBool>,
}

impl UpdateHandle {
    pub fn new() -> Self {
        Self {
            state: Arc::new(Mutex::new(UpdateStatus::Idle)),
            cancel: Arc::new(AtomicBool::new(false)),
        }
    }

    pub fn status(&self) -> UpdateStatus {
        self.state
            .lock()
            .map(|g| g.clone())
            .unwrap_or(UpdateStatus::Idle)
    }

    pub fn dismiss(&self) {
        if let Ok(mut g) = self.state.lock() {
            if matches!(
                *g,
                UpdateStatus::Restarting
                    | UpdateStatus::Downloading {
                        phase: "Installing & restarting…",
                        ..
                    }
            ) {
                return;
            }
            self.cancel.store(true, Ordering::Relaxed);
            if matches!(*g, UpdateStatus::Downloading { .. }) {
                return;
            }
            *g = UpdateStatus::Idle;
        }
    }

    pub fn start_check(&self) {
        if let Ok(mut g) = self.state.lock() {
            if matches!(
                *g,
                UpdateStatus::Checking | UpdateStatus::Downloading { .. }
            ) {
                return;
            }
            self.cancel.store(false, Ordering::Relaxed);
            *g = UpdateStatus::Checking;
        }
        let state = Arc::clone(&self.state);
        std::thread::spawn(move || {
            let next = match check_latest() {
                Ok(Some(info)) => UpdateStatus::Available(info),
                Ok(None) => UpdateStatus::UpToDate(env!("CARGO_PKG_VERSION").to_string()),
                Err(e) => UpdateStatus::Error(e),
            };
            if let Ok(mut g) = state.lock() {
                *g = next;
            }
        });
    }

    pub fn start_install(&self, info: ReleaseInfo) {
        self.cancel.store(false, Ordering::Relaxed);
        if let Ok(mut g) = self.state.lock() {
            *g = UpdateStatus::Downloading {
                version: info.version.clone(),
                downloaded: 0,
                total: info.asset_size,
                phase: "Downloading update…",
            };
        }
        let state = Arc::clone(&self.state);
        let cancel = Arc::clone(&self.cancel);
        std::thread::spawn(
            move || match download_verify_install(&info, &state, &cancel) {
                Ok(()) => {
                    if let Ok(mut g) = state.lock() {
                        *g = UpdateStatus::Restarting;
                    }
                }
                Err(e) => {
                    if let Ok(mut g) = state.lock() {
                        *g = if cancel.load(Ordering::Relaxed) {
                            UpdateStatus::Idle
                        } else {
                            UpdateStatus::Error(e)
                        };
                    }
                }
            },
        );
    }
}

#[derive(Deserialize)]
struct GhRelease {
    tag_name: String,
    assets: Vec<GhAsset>,
}

#[derive(Deserialize)]
struct GhAsset {
    name: String,
    browser_download_url: String,
    size: u64,
}

fn parse_semver(s: &str) -> Option<(u64, u64, u64)> {
    let clean = s.trim().trim_start_matches(['v', 'V']);
    let core = clean.split(['-', '+']).next()?;
    let mut parts = core.split('.');
    let maj = parts.next()?.parse().ok()?;
    let min = parts.next()?.parse().ok()?;
    let pat = parts.next()?.parse().ok()?;
    Some((maj, min, pat))
}

pub fn is_newer(latest: &str, current: &str) -> bool {
    match (parse_semver(latest), parse_semver(current)) {
        (Some(l), Some(c)) => l > c,
        _ => false,
    }
}

fn is_windows_installed() -> bool {
    #[cfg(target_os = "windows")]
    {
        if let Ok(exe) = std::env::current_exe() {
            let s = exe.to_string_lossy().to_ascii_lowercase();
            return s.contains("\\programs\\agentledger\\");
        }
    }
    false
}

fn select_asset<'a>(
    assets: &'a [GhAsset],
    version: &str,
    installed: bool,
) -> Option<(&'a GhAsset, bool)> {
    #[cfg(target_os = "linux")]
    {
        let _ = (version, installed);
        let target = format!("agent-ledger-linux-{}.tar.gz", std::env::consts::ARCH);
        assets.iter().find(|a| a.name == target).map(|a| (a, false))
    }
    #[cfg(target_os = "windows")]
    {
        let setup_name = format!("AgentLedger-Setup-{version}.exe");
        let portable_name = format!("agent-ledger-{version}-portable.exe");
        if installed {
            if let Some(a) = assets.iter().find(|a| a.name == setup_name) {
                return Some((a, true));
            }
        }
        if let Some(a) = assets.iter().find(|a| a.name == portable_name) {
            return Some((a, false));
        }
        assets
            .iter()
            .find(|a| a.name == setup_name)
            .map(|a| (a, true))
    }
}

fn check_latest() -> Result<Option<ReleaseInfo>, String> {
    let body = http_get_text(RELEASES_API)?;
    let rel: GhRelease =
        serde_json::from_str(&body).map_err(|e| format!("Invalid release response: {e}"))?;
    release_info(rel)
}

fn release_info(rel: GhRelease) -> Result<Option<ReleaseInfo>, String> {
    let current = env!("CARGO_PKG_VERSION");
    if !is_newer(&rel.tag_name, current) {
        return Ok(None);
    }
    let version = rel.tag_name.trim_start_matches(['v', 'V']).to_string();
    let (asset, is_windows_installer) = select_asset(&rel.assets, &version, is_windows_installed())
        .ok_or_else(|| format!("No compatible release asset found for {}", rel.tag_name))?;
    let sums_url = rel
        .assets
        .iter()
        .find(|a| a.name == "SHA256SUMS.txt")
        .map(|a| a.browser_download_url.clone())
        .ok_or("Missing SHA256SUMS.txt. Update cancelled.")?;

    Ok(Some(ReleaseInfo {
        version,
        asset_name: asset.name.clone(),
        asset_url: asset.browser_download_url.clone(),
        asset_size: asset.size,
        sums_url,
        is_windows_installer,
    }))
}

fn download_verify_install(
    info: &ReleaseInfo,
    state: &Arc<Mutex<UpdateStatus>>,
    cancel: &Arc<AtomicBool>,
) -> Result<(), String> {
    let stage = std::env::temp_dir().join(format!("agent-ledger-update-{}", std::process::id()));
    cleanup_dir(&stage);
    fs::create_dir_all(&stage).map_err(|e| format!("Could not create temp dir: {e}"))?;

    let asset_path = stage.join(&info.asset_name);
    download_with_progress(
        &info.asset_url,
        &asset_path,
        info.asset_size,
        &info.version,
        state,
        cancel,
    )?;
    if cancel.load(Ordering::Relaxed) {
        cleanup_dir(&stage);
        return Err("Cancelled".to_string());
    }

    {
        let sums_url = &info.sums_url;
        if let Ok(mut g) = state.lock() {
            *g = UpdateStatus::Downloading {
                version: info.version.clone(),
                downloaded: info.asset_size,
                total: info.asset_size,
                phase: "Verifying checksum…",
            };
        }
        let sums = http_get_text(sums_url)?;
        verify_sha256(&asset_path, &sums, &info.asset_name)?;
    }

    {
        let mut g = state.lock().map_err(|_| "Update state unavailable")?;
        if cancel.load(Ordering::Relaxed) {
            cleanup_dir(&stage);
            return Err("Cancelled".into());
        }
        *g = UpdateStatus::Downloading {
            version: info.version.clone(),
            downloaded: info.asset_size,
            total: info.asset_size,
            phase: "Installing & restarting…",
        };
    }

    install_and_restart(&stage, &asset_path, info)
}

fn download_with_progress(
    url: &str,
    dest: &Path,
    total: u64,
    version: &str,
    state: &Arc<Mutex<UpdateStatus>>,
    cancel: &Arc<AtomicBool>,
) -> Result<(), String> {
    let mut child = spawn_download(url, dest)?;
    loop {
        if cancel.load(Ordering::Relaxed) {
            let _ = child.kill();
            let _ = child.wait();
            return Err("Cancelled".to_string());
        }
        let downloaded = fs::metadata(dest).map(|m| m.len()).unwrap_or(0);
        if let Ok(mut g) = state.lock() {
            *g = UpdateStatus::Downloading {
                version: version.to_string(),
                downloaded: downloaded.min(total.max(downloaded)),
                total,
                phase: "Downloading update…",
            };
        }
        match child.try_wait() {
            Ok(Some(status)) => {
                if status.success() {
                    return Ok(());
                }
                return Err(format!("Download failed (exit code {:?})", status.code()));
            }
            Ok(None) => std::thread::sleep(std::time::Duration::from_millis(80)),
            Err(e) => return Err(format!("Download error: {e}")),
        }
    }
}

#[cfg(target_os = "linux")]
fn http_get_text(url: &str) -> Result<String, String> {
    let ua = format!("agent-ledger/{}", env!("CARGO_PKG_VERSION"));
    let out = Command::new("curl")
        .args(["-fsSL", "-A", &ua, url])
        .output()
        .map_err(|e| format!("Failed to run curl: {e}"))?;
    if !out.status.success() {
        let msg = String::from_utf8_lossy(&out.stderr);
        return Err(format!("Network request failed: {}", msg.trim()));
    }
    String::from_utf8(out.stdout).map_err(|e| format!("Invalid UTF-8 response: {e}"))
}

#[cfg(target_os = "linux")]
fn spawn_download(url: &str, dest: &Path) -> Result<std::process::Child, String> {
    let ua = format!("agent-ledger/{}", env!("CARGO_PKG_VERSION"));
    Command::new("curl")
        .args(["-fsSL", "-A", &ua, "-o"])
        .arg(dest)
        .arg(url)
        .spawn()
        .map_err(|e| format!("Failed to run curl: {e}"))
}

#[cfg(target_os = "windows")]
fn ps_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "''"))
}

#[cfg(target_os = "windows")]
fn http_get_text(url: &str) -> Result<String, String> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let ua = format!("agent-ledger/{}", env!("CARGO_PKG_VERSION"));
    let script = format!(
        "[Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12; \
         $wc = New-Object System.Net.WebClient; \
         $wc.Encoding = [System.Text.Encoding]::UTF8; \
         $wc.Headers.Add('User-Agent', {}); \
         $wc.DownloadString({})",
        ps_quote(&ua),
        ps_quote(url)
    );
    let out = Command::new("powershell")
        .args([
            "-NoProfile",
            "-ExecutionPolicy",
            "Bypass",
            "-Command",
            &script,
        ])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map_err(|e| format!("Failed to run PowerShell: {e}"))?;
    if !out.status.success() {
        let msg = String::from_utf8_lossy(&out.stderr);
        return Err(format!("Network request failed: {}", msg.trim()));
    }
    String::from_utf8(out.stdout).map_err(|e| format!("Invalid UTF-8 response: {e}"))
}

#[cfg(target_os = "windows")]
fn spawn_download(url: &str, dest: &Path) -> Result<std::process::Child, String> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let ua = format!("agent-ledger/{}", env!("CARGO_PKG_VERSION"));
    let dest_str = dest.to_string_lossy();
    let script = format!(
        "[Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12; \
         $wc = New-Object System.Net.WebClient; \
         $wc.Headers.Add('User-Agent', {}); \
         $wc.DownloadFile({}, {})",
        ps_quote(&ua),
        ps_quote(url),
        ps_quote(&dest_str)
    );
    Command::new("powershell")
        .args([
            "-NoProfile",
            "-ExecutionPolicy",
            "Bypass",
            "-Command",
            &script,
        ])
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
        .map_err(|e| format!("Failed to run PowerShell: {e}"))
}

#[cfg(target_os = "linux")]
fn install_and_restart(stage: &Path, archive: &Path, _info: &ReleaseInfo) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;

    let extract_dir = stage.join("extracted");
    fs::create_dir_all(&extract_dir).map_err(|e| e.to_string())?;
    let status = Command::new("tar")
        .args(["-xzf"])
        .arg(archive)
        .arg("-C")
        .arg(&extract_dir)
        .status()
        .map_err(|e| format!("Failed to extract archive: {e}"))?;
    if !status.success() {
        return Err("Failed to extract update archive.".to_string());
    }

    let new_bin = find_binary(&extract_dir, "agent-ledger")
        .ok_or_else(|| "Updated binary not found in archive.".to_string())?;
    let current = std::env::current_exe().map_err(|e| e.to_string())?;
    let parent = current
        .parent()
        .ok_or_else(|| "Cannot determine binary directory.".to_string())?;
    let staged = parent.join(format!(".agent-ledger-update-{}", std::process::id()));
    fs::copy(&new_bin, &staged)
        .map_err(|e| format!("Cannot write update to {}: {e}", parent.display()))?;
    fs::set_permissions(&staged, fs::Permissions::from_mode(0o755)).map_err(|e| e.to_string())?;
    fs::rename(&staged, &current)
        .map_err(|e| format!("Cannot replace {}: {e}", current.display()))?;

    cleanup_dir(stage);
    Command::new(&current)
        .spawn()
        .map_err(|e| format!("Updated, but failed to relaunch: {e}"))?;
    Ok(())
}

#[cfg(target_os = "linux")]
fn find_binary(dir: &Path, name: &str) -> Option<std::path::PathBuf> {
    let rd = fs::read_dir(dir).ok()?;
    for entry in rd.flatten() {
        let p = entry.path();
        if p.is_dir() {
            let candidate = p.join(name);
            if candidate.is_file() {
                return Some(candidate);
            }
        } else if p.file_name().is_some_and(|n| n == name) {
            return Some(p);
        }
    }
    None
}

#[cfg(target_os = "windows")]
fn install_and_restart(stage: &Path, asset: &Path, info: &ReleaseInfo) -> Result<(), String> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;

    let current = std::env::current_exe().map_err(|e| e.to_string())?;
    if info.is_windows_installer {
        let cmd = format!(
            "ping 127.0.0.1 -n 2 > nul & \"{}\" /S & start \"\" \"{}\"",
            asset.display(),
            current.display()
        );
        Command::new("cmd")
            .args(["/C", &cmd])
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
            .map_err(|e| format!("Failed to launch installer: {e}"))?;
        return Ok(());
    }

    let old = current.with_extension("exe.old");
    cleanup_file(&old);
    fs::rename(&current, &old).map_err(|e| format!("Cannot stage current executable: {e}"))?;
    if let Err(e) = fs::copy(asset, &current) {
        if let Err(restore) = fs::rename(&old, &current) {
            eprintln!(
                "Couldn't restore previous executable {}: {restore}",
                old.display()
            );
        }
        return Err(format!("Cannot install new executable: {e}"));
    }
    cleanup_dir(stage);
    Command::new(&current)
        .spawn()
        .map_err(|e| format!("Updated, but failed to relaunch: {e}"))?;
    Ok(())
}

fn verify_sha256(file: &Path, sums_text: &str, asset_name: &str) -> Result<(), String> {
    let expected = sums_text
        .lines()
        .find_map(|line| {
            let mut parts = line.split_whitespace();
            let hash = parts.next()?;
            let name = parts.next()?.trim_start_matches('*');
            (name == asset_name).then(|| hash.to_ascii_lowercase())
        })
        .ok_or_else(|| format!("Checksum for {asset_name} missing in SHA256SUMS.txt"))?;
    let bytes = fs::read(file).map_err(|e| format!("Cannot read downloaded file: {e}"))?;
    let actual = sha256_hex(&bytes);
    if actual != expected {
        return Err("Checksum verification failed; update aborted.".to_string());
    }
    Ok(())
}

fn sha256_hex(data: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    use std::fmt::Write;
    let mut hex = String::with_capacity(64);
    for byte in Sha256::digest(data) {
        write!(hex, "{byte:02x}").unwrap();
    }
    hex
}

#[cfg(test)]
mod tests {
    use super::{is_newer, sha256_hex};

    #[test]
    fn requires_checksum_manifest() {
        let rel=serde_json::from_value(serde_json::json!({"tag_name":"v999.1.0","assets":[
            {"name":"agent-ledger-999.1.0-portable.exe","browser_download_url":"unused","size":1},
            {"name":format!("agent-ledger-linux-{}.tar.gz",std::env::consts::ARCH),"browser_download_url":"unused","size":1}
        ]})).unwrap();
        assert!(super::release_info(rel).unwrap_err().contains("SHA256SUMS"));
    }

    #[test]
    fn cancellation_stays_set_while_verifying() {
        let h = super::UpdateHandle::new();
        *h.state.lock().unwrap() = super::UpdateStatus::Downloading {
            version: "1".into(),
            downloaded: 1,
            total: 1,
            phase: "Verifying checksum…",
        };
        h.dismiss();
        h.start_check();
        assert!(h.cancel.load(super::Ordering::Relaxed));
    }
    #[test]
    fn semver_comparison() {
        assert!(is_newer("v1.3.0", "1.2.0"));
        assert!(is_newer("1.2.1", "1.2.0"));
        assert!(!is_newer("v1.2.0", "1.2.0"));
        assert!(!is_newer("v1.1.9", "1.2.0"));
    }

    #[test]
    fn sha256_vectors() {
        assert_eq!(
            sha256_hex(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }
}
