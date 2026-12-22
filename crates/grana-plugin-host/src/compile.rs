use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use grana_plugin_api::Manifest;

use crate::registry::PluginError;

pub(crate) fn build(manifest_path: &Path) -> Result<PathBuf, PluginError> {
    let directory = manifest_path.parent().ok_or_else(|| PluginError::Build {
        path: manifest_path.display().to_string(),
        detail: "the manifest has no parent folder".to_string(),
    })?;
    let cargo_toml = directory.join("Cargo.toml");
    if !cargo_toml.is_file() {
        return Ok(manifest_path.to_path_buf());
    }
    let manifest = Manifest::read(manifest_path)?;
    let target = grana_base::dir::cache()
        .unwrap_or_else(|| directory.join("target"))
        .join("plugin-build")
        .join(&manifest.name);
    let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    let output = Command::new(cargo)
        .arg("build")
        .arg("--release")
        .arg("--target")
        .arg("wasm32-wasip2")
        .arg("--manifest-path")
        .arg(&cargo_toml)
        .arg("--target-dir")
        .arg(&target)
        .output()
        .map_err(|error| PluginError::Build {
            path: cargo_toml.display().to_string(),
            detail: format!("failed to run cargo: {error}"),
        })?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let tail = stderr
            .lines()
            .rev()
            .take(8)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect::<Vec<_>>()
            .join("\n");
        return Err(PluginError::Build {
            path: cargo_toml.display().to_string(),
            detail: format!(
                "{tail}\ninstall the wasm32-wasip2 target with `rustup target add wasm32-wasip2`"
            ),
        });
    }
    let stem = Path::new(&manifest.wasm)
        .file_stem()
        .and_then(|stem| stem.to_str())
        .ok_or_else(|| PluginError::Build {
            path: manifest_path.display().to_string(),
            detail: format!("the wasm file name {} has no stem", manifest.wasm),
        })?;
    let artifact = target
        .join("wasm32-wasip2")
        .join("release")
        .join(format!("{stem}.wasm"));
    if !artifact.is_file() {
        return Err(PluginError::Build {
            path: cargo_toml.display().to_string(),
            detail: format!(
                "cargo produced no {}; make the [lib] name match the manifest wasm file",
                artifact.display()
            ),
        });
    }
    let destination = directory.join(&manifest.wasm);
    fs::copy(&artifact, &destination).map_err(|error| PluginError::Io {
        action: "copy",
        path: destination.display().to_string(),
        detail: error.to_string(),
    })?;
    Ok(manifest_path.to_path_buf())
}
