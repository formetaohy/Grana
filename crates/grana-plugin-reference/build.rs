use std::path::{Path, PathBuf};
use std::process::Command;

fn main() {
    let manifest_dir =
        std::env::var_os("CARGO_MANIFEST_DIR").expect("a build names its crate directory");
    let manifest_dir = Path::new(&manifest_dir);
    let guest = manifest_dir.join("../grana-plugin-guest");
    let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    let target_dir = match std::env::var_os("CARGO_TARGET_DIR") {
        Some(dir) => PathBuf::from(dir).join("plugin-guest"),
        None => manifest_dir.join("../../target/plugin-guest"),
    };
    let built = Command::new(cargo)
        .args([
            "build",
            "--release",
            "--target",
            "wasm32-wasip2",
            "--locked",
        ])
        .arg("--manifest-path")
        .arg(guest.join("Cargo.toml"))
        .env("CARGO_TARGET_DIR", &target_dir)
        .env_remove("RUSTFLAGS")
        .status()
        .expect("the reference plugin guest builds with cargo");
    assert!(
        built.success(),
        "the reference plugin guest failed to build for wasm32-wasip2"
    );
    let wasm = target_dir.join("wasm32-wasip2/release/grana_plugin_guest.wasm");
    assert!(
        wasm.is_file(),
        "the reference plugin guest yields its module"
    );
    println!(
        "cargo:rustc-env=GRANA_REFERENCE_PLUGIN_WASM={}",
        wasm.display()
    );
    println!(
        "cargo:rerun-if-changed={}",
        guest.join("src/lib.rs").display()
    );
    println!(
        "cargo:rerun-if-changed={}",
        guest.join("Cargo.toml").display()
    );
    println!(
        "cargo:rerun-if-changed={}",
        guest.join("Cargo.lock").display()
    );
    println!(
        "cargo:rerun-if-changed={}",
        manifest_dir
            .join("../grana-plugin-api/wit/plugin.wit")
            .display()
    );
}
