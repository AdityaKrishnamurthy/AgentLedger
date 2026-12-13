// A GUI app: no console window unless started with --json.
#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]

#[cfg(target_os = "windows")]
mod canvas;
mod cli;
mod derive;
#[cfg(target_os = "windows")]
mod export;
mod fmt;
#[cfg(target_os = "windows")]
mod icon;
mod model;
mod pricing;
mod scan;
#[cfg(target_os = "windows")]
mod setup;
mod store;
#[cfg(target_os = "windows")]
mod text;
#[cfg(target_os = "windows")]
mod theme;
mod time;
#[cfg(target_os = "windows")]
mod trash;
#[cfg(target_os = "windows")]
mod ui;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    #[cfg(target_os = "windows")]
    if args.iter().any(|a| a == "--uninstall") {
        setup::uninstall(args.iter().any(|a| a == "--quiet"), &store::dir());
        return;
    }
    if args
        .iter()
        .skip(1)
        .any(|a| a == "--json" || a == "--card" || a == "--help" || a == "-h")
    {
        cli::run(&args);
    } else {
        #[cfg(target_os = "windows")]
        ui::run();
        #[cfg(target_os = "linux")]
        cli::run(&args);
    }
}
