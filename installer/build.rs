// The installer embeds the release build of the app, so build that first:
//   cargo build --release -p agent-ledger
//   cargo build --release -p agent-ledger-setup
// (scripts/package.ps1 does both.)
#[path = "../src/icon.rs"]
mod icon;
#[path = "../build-support/winres.rs"]
mod winres;

use std::path::PathBuf;

fn main() {
    let here = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
    let root = here.parent().unwrap().to_path_buf();
    let app = root.join("target").join("release").join("agent-ledger.exe");
    println!("cargo:rerun-if-changed={}", app.display());
    println!("cargo:rerun-if-changed=../Cargo.toml");
    if !app.exists() {
        panic!(
            "{} is missing: run `cargo build --release -p agent-ledger` first",
            app.display()
        );
    }
    // The installer reports the app's version, not its own.
    let toml = std::fs::read_to_string(root.join("Cargo.toml")).unwrap();
    let version = toml
        .lines()
        .find_map(|l| {
            l.strip_prefix("version = \"")
                .and_then(|v| v.strip_suffix('"'))
        })
        .expect("version in Cargo.toml");
    println!("cargo:rustc-env=APP_VERSION={version}");
    println!("cargo:rustc-env=APP_EXE={}", app.display());

    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        println!("cargo:rustc-link-arg-bins=/MANIFEST:EMBED");
        println!(
            "cargo:rustc-link-arg-bins=/MANIFESTINPUT:{}",
            root.join("app.manifest").display()
        );
        let res = PathBuf::from(std::env::var("OUT_DIR").unwrap()).join("icon.res");
        winres::write_icon_res(&res);
        println!("cargo:rustc-link-arg-bins={}", res.display());
    }
}
