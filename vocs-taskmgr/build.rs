//! Puts the icon, the manifest and the version into the programs.

use std::env::{var, var_os};
use std::path::PathBuf;
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=assets/icon.ico");
    println!("cargo:rerun-if-changed=assets/app.manifest");
    if var_os("CARGO_CFG_WINDOWS").is_none() {
        return;
    }
    for (program, about) in
        [("vocs-taskmgr", "vocs task manager"), ("vtm", "vocs task manager for the terminal")]
    {
        winresource::WindowsResource::new()
            .set_icon("assets/icon.ico")
            .set_manifest_file("assets/app.manifest")
            .set("ProductName", "vocs task manager")
            .set("FileDescription", about)
            .compile_for(program)
            .expect("windres (GNU) or rc.exe (MSVC) compiles the resources");
    }
    if var("CARGO_CFG_TARGET_ENV").is_ok_and(|env| env == "gnu") {
        leave_out_the_default_manifest();
    }
}

/// gcc for Windows links a manifest of its own, `default-manifest.o`, next to ours. It looks for
/// that file in `-B` folders first, and finds an empty one there.
fn leave_out_the_default_manifest() {
    let folder = PathBuf::from(var_os("OUT_DIR").expect("set by cargo")).join("no-manifest");
    std::fs::create_dir_all(&folder).expect("the build folder is writable");
    let source = folder.join("empty.s");
    std::fs::write(&source, "").expect("the build folder is writable");
    let object = folder.join("default-manifest.o");
    let made = Command::new("as").arg(&source).arg("-o").arg(object).status();
    if made.is_ok_and(|status| status.success()) {
        println!("cargo:rustc-link-arg-bins=-B{}", folder.display());
    }
}
