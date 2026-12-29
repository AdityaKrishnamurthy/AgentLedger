// A GUI app: no console window unless started with --json.
#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]

mod canvas;
mod cleanup;
mod cli;
mod derive;
mod export;
mod fmt;
mod icon;
mod model;
mod pricing;
mod report;
mod scan;
#[cfg(target_os = "windows")]
mod setup;
mod store;
#[cfg(target_os = "windows")]
mod text;
#[cfg(target_os = "linux")]
#[path = "text_linux.rs"]
mod text;
mod theme;
mod time;
mod trash;
mod ui;
mod update;

fn main() {
    #[cfg(target_os = "windows")]
    if let Ok(exe) = std::env::current_exe() {
        let old = exe.with_extension("exe.old");
        if old.exists() {
            let _ = std::fs::remove_file(old);
        }
    }
    let args: Vec<String> = std::env::args().collect();
    #[cfg(target_os = "windows")]
    if args.iter().any(|a| a == "--uninstall") {
        setup::uninstall(args.iter().any(|a| a == "--quiet"), &store::dir());
        return;
    }
    if args.len() > 1 {
        let result = cli::run(&args);
        #[cfg(windows)]
        text::shutdown();
        if let Err(e) = result {
            eprintln!("{e}");
            std::process::exit(1);
        }
    } else {
        ui::run();
        #[cfg(windows)]
        text::shutdown();
    }
}
