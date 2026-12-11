//! Session deletion always goes to the Recycle Bin, never a hard delete.

use std::os::windows::ffi::OsStrExt;
use std::path::PathBuf;
use windows_sys::Win32::UI::Shell::{
    SHFileOperationW, FOF_ALLOWUNDO, FOF_NOCONFIRMATION, FOF_NOERRORUI, FOF_SILENT, FO_DELETE, SHFILEOPSTRUCTW,
};

pub fn recycle(paths: &[PathBuf]) -> Result<(), String> {
    let mut from: Vec<u16> = Vec::new();
    for p in paths.iter().filter(|p| p.is_absolute() && p.exists()) {
        from.extend(p.as_os_str().encode_wide());
        from.push(0);
    }
    if from.is_empty() {
        return Ok(());
    }
    from.push(0);
    let mut op: SHFILEOPSTRUCTW = unsafe { std::mem::zeroed() };
    op.wFunc = FO_DELETE as _;
    op.pFrom = from.as_ptr();
    op.fFlags = (FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_SILENT | FOF_NOERRORUI) as _;
    let rc = unsafe { SHFileOperationW(&mut op) };
    if rc != 0 {
        Err(format!("Windows could not move the files (code {rc:#x}). Close the agent if it is still using them."))
    } else if op.fAnyOperationsAborted != 0 {
        Err("The move to the Recycle Bin was cancelled.".to_string())
    } else {
        Ok(())
    }
}

/// Deletes an OpenCode session through OpenCode's own CLI, so it keeps its
/// tables (messages, parts, sub-sessions) consistent.
pub fn opencode_delete(id: &str) -> Result<(), String> {
    use std::os::windows::process::CommandExt;
    if id.is_empty() || !id.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-') {
        return Err(format!("Unexpected OpenCode session id: {id}"));
    }
    // `opencode` is an npm .cmd shim, so it has to go through cmd.
    let out = std::process::Command::new("cmd")
        .args(["/d", "/c", "opencode", "session", "delete", id])
        .creation_flags(0x0800_0000) // CREATE_NO_WINDOW
        .output()
        .map_err(|e| format!("Couldn't run OpenCode: {e}"))?;
    if out.status.success() {
        Ok(())
    } else {
        let err = String::from_utf8_lossy(&out.stderr);
        let line = err.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("unknown error");
        Err(format!("OpenCode couldn't delete the session: {}", line.trim()))
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn refuses_odd_opencode_ids() {
        assert!(super::opencode_delete("ses_1 & del x").is_err());
        assert!(super::opencode_delete("").is_err());
    }
}
