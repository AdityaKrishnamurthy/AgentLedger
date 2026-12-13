// Embeds app.manifest (per-monitor DPI awareness, modern common controls,
// UTF-8 code page) and the icon resource with the MSVC linker, so no
// resource compiler is needed.
// Cargo compiles build scripts for the host, including when targeting MSVC from Linux.
#[path = "src/icon.rs"]
mod icon;
#[path = "build-support/winres.rs"]
mod winres;

fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    println!("cargo:rerun-if-changed=app.manifest");
    println!("cargo:rerun-if-changed=src/icon.rs");
    println!("cargo:rerun-if-changed=build-support/winres.rs");
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        let root = std::path::PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
        println!("cargo:rustc-link-arg-bins=/MANIFEST:EMBED");
        println!(
            "cargo:rustc-link-arg-bins=/MANIFESTINPUT:{}",
            root.join("app.manifest").display()
        );
        let res = std::path::PathBuf::from(std::env::var("OUT_DIR").unwrap()).join("icon.res");
        winres::write_icon_res(&res);
        println!("cargo:rustc-link-arg-bins={}", res.display());
    }
}
