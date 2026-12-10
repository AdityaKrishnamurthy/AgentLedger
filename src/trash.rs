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
