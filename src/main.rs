mod cli;
mod derive;
mod fmt;
mod model;
mod pricing;
mod scan;
mod store;
mod time;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    cli::run(&args);
}
