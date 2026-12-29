//! Agent Ledger setup: one exe that carries the app and installs it for the
//! current user. `/S` (or `--silent`) installs without asking.
#![windows_subsystem = "windows"]

#[path = "../../src/setup.rs"]
mod setup;

use std::path::Path;
use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Controls::{
    LoadIconWithScaleDown, TaskDialogIndirect, TASKDIALOGCONFIG, TASKDIALOG_BUTTON,
    TDCBF_CANCEL_BUTTON, TDCBF_CLOSE_BUTTON, TDF_ALLOW_DIALOG_CANCELLATION, TDF_USE_COMMAND_LINKS,
    TDF_USE_HICON_MAIN,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GetSystemMetrics, MessageBoxW, HICON, IDRETRY, MB_ICONERROR, MB_ICONWARNING, MB_OK,
    MB_RETRYCANCEL, SM_CXICON,
};

static APP: &[u8] = include_bytes!(env!("APP_EXE"));
const VERSION: &str = env!("APP_VERSION");

const ID_INSTALL: i32 = 100;
const ID_OPEN: i32 = 101;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let silent = args.iter().any(|a| {
        matches!(
            a.to_ascii_lowercase().as_str(),
            "/s" | "/silent" | "--silent"
        )
    });
    let dir = setup::install_dir();
    let exe = dir.join(setup::EXE);
    let update = exe.exists() || setup::is_registered();

    let desktop = if silent {
        false
    } else {
        match ask_install(&dir, update) {
            Some(d) => d,
            None => return,
        }
    };

    if let Err(e) = install(&dir, &exe, desktop, silent) {
        if !silent {
            message(
                &format!("Agent Ledger couldn't be installed.\n\n{e}"),
                MB_OK | MB_ICONERROR,
            );
        }
        std::process::exit(1);
    }
    if !silent && finished(update) {
        let _ = std::process::Command::new(&exe).current_dir(&dir).spawn();
    }
}

fn install(dir: &Path, exe: &Path, desktop: bool, silent: bool) -> Result<(), String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    loop {
        match std::fs::write(exe, APP) {
            Ok(()) => break,
            // The app is open (sharing violation or access denied on a running exe).
            Err(e) if matches!(e.raw_os_error(), Some(5) | Some(32)) && !silent => {
                let retry = message(
                    "Agent Ledger is open. Close it, then choose Retry.",
                    MB_RETRYCANCEL | MB_ICONWARNING,
                ) == IDRETRY;
                if !retry {
                    return Err("Agent Ledger was still open.".into());
                }
            }
            Err(e) => return Err(format!("{}: {e}", exe.display())),
        }
    }
    if let Some(link) = setup::start_menu_link() {
        setup::create_shortcut(
            &link,
            exe,
            "Sessions, tokens and API cost for your AI coding agents",
        )?;
    }
    match setup::desktop_link() {
        Some(link) if desktop => setup::create_shortcut(&link, exe, "Agent Ledger")?,
        // Re-running setup without the box ticked takes the desktop shortcut away.
        Some(link) => {
            let _ = std::fs::remove_file(link);
        }
        None => {}
    }
    setup::register(exe, VERSION, APP.len() as u64)?;
    setup::refresh_shell();
    Ok(())
}

fn message(text: &str, flags: u32) -> i32 {
    let t = setup::wide(text);
    let c = setup::wide("Agent Ledger Setup");
    unsafe { MessageBoxW(std::ptr::null_mut(), t.as_ptr(), c.as_ptr(), flags) }
}

fn icon() -> HICON {
    let mut h: HICON = std::ptr::null_mut();
    unsafe {
        let size = GetSystemMetrics(SM_CXICON).max(32);
        // Resource id 1: the group icon written by build-support/winres.rs.
        LoadIconWithScaleDown(
            GetModuleHandleW(std::ptr::null()),
            1 as _,
            size,
            size,
            &mut h,
        );
    }
    h
}

struct Dialog {
    title: Vec<u16>,
    main: Vec<u16>,
    content: Vec<u16>,
    footer: Vec<u16>,
    verify: Option<Vec<u16>>,
    buttons: Vec<(i32, Vec<u16>)>,
    common: i32,
}

/// Returns (pressed button, verification box ticked).
fn show(d: &Dialog) -> (i32, bool) {
    let btns: Vec<TASKDIALOG_BUTTON> = d
        .buttons
        .iter()
        .map(|(id, t)| TASKDIALOG_BUTTON {
            nButtonID: *id,
            pszButtonText: t.as_ptr(),
        })
        .collect();
    unsafe {
        let mut c: TASKDIALOGCONFIG = std::mem::zeroed();
        c.cbSize = std::mem::size_of::<TASKDIALOGCONFIG>() as u32;
        c.hwndParent = std::ptr::null_mut::<std::ffi::c_void>() as HWND;
        c.hInstance = GetModuleHandleW(std::ptr::null());
        c.dwFlags = TDF_ALLOW_DIALOG_CANCELLATION | TDF_USE_COMMAND_LINKS | TDF_USE_HICON_MAIN;
        c.dwCommonButtons = d.common;
        c.pszWindowTitle = d.title.as_ptr();
        c.Anonymous1.hMainIcon = icon();
        c.pszMainInstruction = d.main.as_ptr();
        c.pszContent = d.content.as_ptr();
        c.cButtons = btns.len() as u32;
        c.pButtons = btns.as_ptr();
        c.nDefaultButton = btns.first().map(|b| b.nButtonID).unwrap_or(0);
        if let Some(v) = &d.verify {
            c.pszVerificationText = v.as_ptr();
        }
        c.pszFooter = d.footer.as_ptr();
        let (mut pressed, mut ticked) = (0i32, 0);
        if TaskDialogIndirect(&c, &mut pressed, std::ptr::null_mut(), &mut ticked) < 0 {
            return (0, false);
        }
        (pressed, ticked != 0)
    }
}

/// None if cancelled, otherwise whether to add a desktop shortcut.
fn ask_install(dir: &Path, update: bool) -> Option<bool> {
    let verb = if update { "Update" } else { "Install" };
    let d = Dialog {
        title: setup::wide("Agent Ledger Setup"),
        main: setup::wide(&if update {
            format!("Update Agent Ledger to {VERSION}")
        } else {
            format!("Install Agent Ledger {VERSION}")
        }),
        content: setup::wide(
            "See sessions, tokens and API cost for Claude Code, Codex, Gemini CLI, OpenCode and \
             Antigravity, and clear out old sessions.\n\nNothing runs in the background or at startup.",
        ),
        footer: setup::wide(&format!("Installs to {}", dir.display())),
        verify: Some(setup::wide("Add a desktop shortcut")),
        buttons: vec![(
            ID_INSTALL,
            setup::wide(&format!("{verb}\nFor this user only. No admin rights needed. Remove it any time from Settings > Apps.")),
        )],
        common: TDCBF_CANCEL_BUTTON,
    };
    match show(&d) {
        (ID_INSTALL, desktop) => Some(desktop),
        _ => None,
    }
}

/// True if the user wants to open the app now.
fn finished(update: bool) -> bool {
    let d = Dialog {
        title: setup::wide("Agent Ledger Setup"),
        main: setup::wide(if update {
            "Agent Ledger is up to date"
        } else {
            "Agent Ledger is installed"
        }),
        content: setup::wide(
            "Find it in the Start menu. It reads your agents' logs each time you open it.",
        ),
        footer: setup::wide(""),
        verify: None,
        buttons: vec![(ID_OPEN, setup::wide("Open Agent Ledger"))],
        common: TDCBF_CLOSE_BUTTON,
    };
    show(&d).0 == ID_OPEN
}
