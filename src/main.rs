// A GUI app: no console window unless started with --json.
#![windows_subsystem = "windows"]

mod canvas;
mod cli;
mod derive;
mod export;
mod fmt;
mod icon;
mod model;
mod pricing;
mod scan;
mod setup;
mod store;
mod text;
mod theme;
mod time;
mod trash;
mod ui;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.iter().any(|a| a == "--uninstall") {
        setup::uninstall(args.iter().any(|a| a == "--quiet"), &store::dir());
        return;
    }
    if args.iter().skip(1).any(|a| a == "--json" || a == "--card" || a == "--help" || a == "-h") {
        cli::run(&args);
    } else {
        ui::run();
    }
}
