//! Put the Windows manifest into the program. It stays a console program, so
//! that a terminal waits for it and receives what it prints.

use std::env::var;

fn main() {
    println!("cargo::rerun-if-changed=windows.manifest");
    let target = |key| var(key).unwrap_or_default();
    if target("CARGO_CFG_TARGET_OS") == "windows" && target("CARGO_CFG_TARGET_ENV") == "msvc" {
        let manifest = format!("{}/windows.manifest", target("CARGO_MANIFEST_DIR"));
        println!("cargo::rustc-link-arg-bins=/MANIFEST:EMBED");
        println!("cargo::rustc-link-arg-bins=/MANIFESTINPUT:{manifest}");
    }
}
