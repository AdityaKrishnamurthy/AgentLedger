//! Per-user install and uninstall, shared by the app (`--uninstall`) and the
//! installer crate. Everything lives under the user's profile, so no admin
//! rights are needed:
//!
//! - `%LOCALAPPDATA%\Programs\AgentLedger\agent-ledger.exe`
//! - a Start Menu shortcut, and optionally one on the desktop
//! - an entry under HKCU so Settings > Apps can remove it
#![allow(
    dead_code,
    reason = "The app and the installer each use a different subset of this module."
)]

use std::ffi::c_void;
use std::os::windows::ffi::OsStringExt;
use std::path::{Path, PathBuf};
use windows_sys::core::{BOOL, GUID, HRESULT, PCWSTR, PWSTR};
use windows_sys::Win32::Foundation::ERROR_SUCCESS;
use windows_sys::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoTaskMemFree, CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED,
};
use windows_sys::Win32::System::Registry::{
    RegCloseKey, RegCreateKeyExW, RegDeleteTreeW, RegOpenKeyExW, RegSetValueExW, HKEY,
    HKEY_CURRENT_USER, KEY_READ, KEY_WRITE, REG_DWORD, REG_OPTION_NON_VOLATILE, REG_SZ,
};
use windows_sys::Win32::UI::Shell::{
    FOLDERID_Desktop, FOLDERID_Programs, FOLDERID_UserProgramFiles, SHChangeNotify,
    SHGetKnownFolderPath, SHCNE_ASSOCCHANGED, SHCNF_IDLIST,
};

pub const NAME: &str = "Agent Ledger";
pub const EXE: &str = "agent-ledger.exe";
pub const PUBLISHER: &str = "Aditya Krishnamurthy";
const UNINSTALL_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\AgentLedger";

pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn wide_path(p: &Path) -> Vec<u16> {
    wide(&p.to_string_lossy())
}

fn known(id: &GUID) -> Option<PathBuf> {
    unsafe {
        let mut p: PWSTR = std::ptr::null_mut();
        if SHGetKnownFolderPath(id, 0, std::ptr::null_mut(), &mut p) != 0 || p.is_null() {
            return None;
        }
        let len = (0..).take_while(|&i| *p.add(i) != 0).count();
        let path = PathBuf::from(std::ffi::OsString::from_wide(std::slice::from_raw_parts(
            p, len,
        )));
        CoTaskMemFree(p as *const c_void);
        Some(path)
    }
}

pub fn install_dir() -> PathBuf {
    known(&FOLDERID_UserProgramFiles)
        .or_else(|| std::env::var_os("LOCALAPPDATA").map(|l| PathBuf::from(l).join("Programs")))
        .unwrap_or_default()
        .join("AgentLedger")
}

pub fn installed_exe() -> PathBuf {
    install_dir().join(EXE)
}

pub fn start_menu_link() -> Option<PathBuf> {
    known(&FOLDERID_Programs).map(|p| p.join(format!("{NAME}.lnk")))
}

pub fn desktop_link() -> Option<PathBuf> {
    known(&FOLDERID_Desktop).map(|p| p.join(format!("{NAME}.lnk")))
}

// ---- Shortcuts through IShellLinkW, called by vtable since windows-sys has no COM wrappers.

const CLSID_SHELL_LINK: GUID = GUID::from_u128(0x00021401_0000_0000_c000_000000000046);
const IID_ISHELL_LINK_W: GUID = GUID::from_u128(0x000214f9_0000_0000_c000_000000000046);
const IID_IPERSIST_FILE: GUID = GUID::from_u128(0x0000010b_0000_0000_c000_000000000046);

type This = *mut c_void;

#[repr(C)]
struct Unknown {
    query_interface: unsafe extern "system" fn(This, *const GUID, *mut This) -> HRESULT,
    add_ref: unsafe extern "system" fn(This) -> u32,
    release: unsafe extern "system" fn(This) -> u32,
}

#[repr(C)]
struct ShellLinkW {
    base: Unknown,
    get_path: usize,
    get_id_list: usize,
    set_id_list: usize,
    get_description: usize,
    set_description: unsafe extern "system" fn(This, PCWSTR) -> HRESULT,
    get_working_directory: usize,
    set_working_directory: unsafe extern "system" fn(This, PCWSTR) -> HRESULT,
    get_arguments: usize,
    set_arguments: usize,
    get_hotkey: usize,
    set_hotkey: usize,
    get_show_cmd: usize,
    set_show_cmd: usize,
    get_icon_location: usize,
    set_icon_location: unsafe extern "system" fn(This, PCWSTR, i32) -> HRESULT,
    set_relative_path: usize,
    resolve: usize,
    set_path: unsafe extern "system" fn(This, PCWSTR) -> HRESULT,
}

#[repr(C)]
struct PersistFile {
    base: Unknown,
    get_class_id: usize,
    is_dirty: usize,
    load: usize,
    save: unsafe extern "system" fn(This, PCWSTR, BOOL) -> HRESULT,
}

pub fn create_shortcut(link: &Path, target: &Path, description: &str) -> Result<(), String> {
    unsafe {
        CoInitializeEx(std::ptr::null(), COINIT_APARTMENTTHREADED as u32);
        let mut obj: This = std::ptr::null_mut();
        let hr = CoCreateInstance(
            &CLSID_SHELL_LINK,
            std::ptr::null_mut(),
            CLSCTX_INPROC_SERVER,
            &IID_ISHELL_LINK_W,
            &mut obj,
        );
        if hr < 0 || obj.is_null() {
            return Err(format!("couldn't create a shortcut (0x{hr:08X})"));
        }
        let sl = &**(obj as *const *const ShellLinkW);
        let t = wide_path(target);
        let dir = wide_path(target.parent().unwrap_or(target));
        let desc = wide(description);
        (sl.set_path)(obj, t.as_ptr());
        (sl.set_working_directory)(obj, dir.as_ptr());
        (sl.set_description)(obj, desc.as_ptr());
        (sl.set_icon_location)(obj, t.as_ptr(), 0);
        let mut pf: This = std::ptr::null_mut();
        let mut result = Err("couldn't save the shortcut".to_string());
        if (sl.base.query_interface)(obj, &IID_IPERSIST_FILE, &mut pf) >= 0 && !pf.is_null() {
            let p = &**(pf as *const *const PersistFile);
            let l = wide_path(link);
            if (p.save)(pf, l.as_ptr(), 1) >= 0 {
                result = Ok(());
            }
            (p.base.release)(pf);
        }
        (sl.base.release)(obj);
        result
    }
}

// ---- The Settings > Apps entry.

fn set_str(key: HKEY, name: &str, value: &str) {
    let n = wide(name);
    let v = wide(value);
    unsafe {
        RegSetValueExW(
            key,
            n.as_ptr(),
            0,
            REG_SZ,
            v.as_ptr() as *const u8,
            (v.len() * 2) as u32,
        )
    };
}

fn set_dword(key: HKEY, name: &str, value: u32) {
    let n = wide(name);
    unsafe {
        RegSetValueExW(
            key,
            n.as_ptr(),
            0,
            REG_DWORD,
            &value as *const u32 as *const u8,
            4,
        )
    };
}

pub fn register(exe: &Path, version: &str, size_bytes: u64) -> Result<(), String> {
    let k = wide(UNINSTALL_KEY);
    let mut key: HKEY = std::ptr::null_mut();
    let rc = unsafe {
        RegCreateKeyExW(
            HKEY_CURRENT_USER,
            k.as_ptr(),
            0,
            std::ptr::null(),
            REG_OPTION_NON_VOLATILE,
            KEY_WRITE,
            std::ptr::null(),
            &mut key,
            std::ptr::null_mut(),
        )
    };
    if rc != ERROR_SUCCESS {
        return Err(format!("couldn't write the uninstall entry (error {rc})"));
    }
    let exe_s = exe.to_string_lossy();
    set_str(key, "DisplayName", NAME);
    set_str(key, "DisplayVersion", version);
    set_str(key, "Publisher", PUBLISHER);
    set_str(key, "DisplayIcon", &format!("{exe_s},0"));
    set_str(
        key,
        "InstallLocation",
        &exe.parent()
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_default(),
    );
    set_str(key, "UninstallString", &format!("\"{exe_s}\" --uninstall"));
    set_str(
        key,
        "QuietUninstallString",
        &format!("\"{exe_s}\" --uninstall --quiet"),
    );
    set_dword(key, "NoModify", 1);
    set_dword(key, "NoRepair", 1);
    set_dword(key, "EstimatedSize", (size_bytes / 1024) as u32);
    unsafe { RegCloseKey(key) };
    Ok(())
}

pub fn is_registered() -> bool {
    let k = wide(UNINSTALL_KEY);
    let mut key: HKEY = std::ptr::null_mut();
    let ok = unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, k.as_ptr(), 0, KEY_READ, &mut key) }
        == ERROR_SUCCESS;
    if ok {
        unsafe { RegCloseKey(key) };
    }
    ok
}

pub fn unregister() {
    let k = wide(UNINSTALL_KEY);
    unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, k.as_ptr()) };
    // RegDeleteTreeW leaves the key itself on some versions; remove it too.
    unsafe { windows_sys::Win32::System::Registry::RegDeleteKeyW(HKEY_CURRENT_USER, k.as_ptr()) };
}

pub fn refresh_shell() {
    unsafe {
        SHChangeNotify(
            SHCNE_ASSOCCHANGED as i32,
            SHCNF_IDLIST,
            std::ptr::null(),
            std::ptr::null(),
        )
    };
}

// ---- Uninstall, run by the installed app as `agent-ledger.exe --uninstall [--quiet]`.

pub fn uninstall(quiet: bool, data: &Path) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        MessageBoxW, IDYES, MB_DEFBUTTON2, MB_ICONINFORMATION, MB_ICONQUESTION, MB_YESNO,
    };
    let ask = |text: &str, flags| -> bool {
        let t = wide(text);
        let c = wide(NAME);
        unsafe { MessageBoxW(std::ptr::null_mut(), t.as_ptr(), c.as_ptr(), flags) == IDYES }
    };
    if !quiet
        && !ask(
            "Remove Agent Ledger from this PC?\n\nYour agents' session files are not touched.",
            MB_YESNO | MB_ICONQUESTION,
        )
    {
        return;
    }
    for link in [start_menu_link(), desktop_link()].into_iter().flatten() {
        let _ = std::fs::remove_file(link);
    }
    unregister();
    if !quiet
        && data.exists()
        && ask(
            &format!(
                "Also delete Agent Ledger's cache and settings?\n\n{}",
                data.display()
            ),
            MB_YESNO | MB_ICONQUESTION | MB_DEFBUTTON2,
        )
    {
        let _ = std::fs::remove_dir_all(data);
    }
    refresh_shell();
    // A running exe can't delete itself, so a hidden cmd removes the folder
    // once this process has exited. Only ever the install folder.
    let dir = install_dir();
    let me = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf));
    if me.as_deref().map(|m| same_dir(m, &dir)).unwrap_or(false) {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let _ = std::process::Command::new("cmd.exe")
            .raw_arg(format!(
                "/d /c ping -n 3 127.0.0.1 >nul & rd /s /q \"{}\"",
                dir.display()
            ))
            .creation_flags(CREATE_NO_WINDOW)
            .spawn();
    }
    if !quiet {
        let t = wide("Agent Ledger was removed.");
        let c = wide(NAME);
        unsafe {
            MessageBoxW(
                std::ptr::null_mut(),
                t.as_ptr(),
                c.as_ptr(),
                MB_ICONINFORMATION,
            )
        };
    }
}

fn same_dir(a: &Path, b: &Path) -> bool {
    match (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
        (Ok(x), Ok(y)) => x == y,
        _ => a
            .to_string_lossy()
            .eq_ignore_ascii_case(&b.to_string_lossy()),
    }
}
