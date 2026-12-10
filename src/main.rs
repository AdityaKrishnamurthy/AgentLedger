// A GUI app: no console window unless started with --json.
#![windows_subsystem = "windows"]

mod canvas;
mod cli;
mod derive;
mod export;
mod fmt;
mod model;
mod pricing;
mod scan;
mod store;
mod time;
mod trash;
mod ui;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.iter().skip(1).any(|a| a == "--json" || a == "--card" || a == "--help" || a == "-h") {
        cli::run(&args);
    } else {
        ui::run();
    }
}
