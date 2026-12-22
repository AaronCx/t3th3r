//! Options for the linker of Microsoft. Other systems need none.

use std::env;
use std::path::Path;

const MANIFEST: &str = "windows.manifest";

fn main() {
    println!("cargo::rerun-if-changed=build.rs");
    println!("cargo::rerun-if-changed={MANIFEST}");
    if env::var("CARGO_CFG_TARGET_ENV").as_deref() != Ok("msvc") {
        return;
    }
    let folder = env::var("CARGO_MANIFEST_DIR").unwrap();
    let manifest = Path::new(&folder).join(MANIFEST);
    for option in [
        // Take the libraries of the program only from System32.
        "/DEPENDENTLOADFLAG:0x800",
        // Open no console window when Task Scheduler starts the program.
        "/MANIFEST:EMBED",
        &format!("/MANIFESTINPUT:{}", manifest.display()),
    ] {
        println!("cargo::rustc-link-arg-bins={option}");
    }
}
