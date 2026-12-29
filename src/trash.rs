//! Session deletion always goes to the Recycle Bin, never a hard delete.

#[cfg(target_os = "windows")]
use std::os::windows::ffi::OsStrExt;
use std::path::PathBuf;
#[cfg(target_os = "windows")]
use windows_sys::Win32::UI::Shell::{
    SHFileOperationW, FOF_ALLOWUNDO, FOF_NOCONFIRMATION, FOF_NOERRORUI, FOF_SILENT, FO_DELETE,
    SHFILEOPSTRUCTW,
};

#[cfg(target_os = "windows")]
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
    let mut op = SHFILEOPSTRUCTW {
        wFunc: FO_DELETE as _,
        pFrom: from.as_ptr(),
        fFlags: (FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_SILENT | FOF_NOERRORUI) as _,
        ..Default::default()
    };
    // SAFETY: op points to live storage and pFrom is a double-NUL-terminated list.
    let rc = unsafe { SHFileOperationW(&mut op) };
    if rc != 0 {
        Err(format!("Windows could not move the files (code {rc:#x}). Close the agent if it is still using them."))
    } else if op.fAnyOperationsAborted != 0 {
        Err("The move to the Recycle Bin was cancelled.".to_string())
    } else {
        Ok(())
    }
}

#[cfg(target_os = "linux")]
pub fn recycle(paths: &[PathBuf]) -> Result<(), String> {
    use gio::prelude::FileExt;

    for path in paths.iter().filter(|path| path.is_absolute()) {
        if let Err(error) = gio::File::for_path(path).trash(gio::Cancellable::NONE) {
            if !error.matches(gio::IOErrorEnum::NotFound) {
                return Err(format!(
                    "Couldn't move {} to Trash: {error}",
                    path.display()
                ));
            }
        }
    }
    Ok(())
}

/// Deletes an OpenCode session through OpenCode's own CLI, so it keeps its
/// tables (messages, parts, sub-sessions) consistent.
pub fn opencode_delete(id: &str, database: &std::path::Path) -> Result<(), String> {
    if id.is_empty()
        || !id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
    {
        return Err(format!("Unexpected OpenCode session id: {id}"));
    }
    let out = opencode_command(id)
        .env("OPENCODE_DB", database)
        .output()
        .map_err(|e| format!("Couldn't run OpenCode: {e}"))?;
    if out.status.success() {
        Ok(())
    } else {
        let err = String::from_utf8_lossy(&out.stderr);
        let line = err
            .lines()
            .rev()
            .find(|l| !l.trim().is_empty())
            .unwrap_or("unknown error");
        Err(format!(
            "OpenCode couldn't delete the session: {}",
            line.trim()
        ))
    }
}

#[cfg(target_os = "windows")]
fn opencode_command(id: &str) -> std::process::Command {
    use std::os::windows::process::CommandExt;
    // `opencode` can be an npm .cmd shim.
    let mut command = std::process::Command::new("cmd");
    command
        .args(["/d", "/c", "opencode", "session", "delete", id])
        .creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    command
}

#[cfg(target_os = "linux")]
fn opencode_command(id: &str) -> std::process::Command {
    let mut command = std::process::Command::new("opencode");
    command.args(["session", "delete", "--", id]);
    command
}

#[cfg(test)]
mod tests {
    #[test]
    fn refuses_odd_opencode_ids() {
        assert!(super::opencode_delete("ses_1 & del x", "test.db".as_ref()).is_err());
        assert!(super::opencode_delete("", "test.db".as_ref()).is_err());
    }
}
