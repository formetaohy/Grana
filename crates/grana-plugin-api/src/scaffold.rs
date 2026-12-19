use std::path::{Path, PathBuf};

use thiserror::Error;

use crate::manifest::{Capabilities, Limits, Manifest, Parameter, Parameters, plain};

const WIT: &str = include_str!("../wit/plugin.wit");

const GUEST: &str = r#"wit_bindgen::generate!({
    path: "wit/plugin.wit",
    world: "plugin",
});

use exports::grana::plugin::{channel, measure, transform};

struct Guest;

impl channel::Guest for Guest {
    fn process(values: Vec<f32>, params: Vec<f32>) -> Result<Vec<f32>, String> {
        let gain = params.first().copied().unwrap_or(1.0);
        if !gain.is_finite() {
            return Err("the gain must be finite".to_string());
        }
        Ok(values.into_iter().map(|value| value * gain).collect())
    }
}

impl transform::Guest for Guest {
    fn transform(
        spots: Vec<transform::SpotData>,
        _params: Vec<f32>,
    ) -> Result<Vec<transform::SpotData>, String> {
        Ok(spots)
    }
}

impl measure::Guest for Guest {
    fn measure(
        rows: Vec<measure::MeasureData>,
        _params: Vec<f32>,
    ) -> Result<Vec<f32>, String> {
        Ok(vec![0.0; rows.len()])
    }
}

export!(Guest);
"#;

const CARGO: &str = r#"[package]
name = "__PACKAGE__"
version = "0.1.0"
edition = "2021"
license = "MIT"

[workspace]

[lib]
name = "__LIB__"
crate-type = ["cdylib"]

[dependencies]
wit-bindgen = "0.63"

[profile.release]
opt-level = "z"
lto = true
codegen-units = 1
panic = "abort"
"#;

#[derive(Debug, Error)]
pub enum ScaffoldError {
    #[error("the plugin name {name} is not a plain name")]
    Name { name: String },
    #[error("the plugin destination {path} already holds files")]
    Occupied { path: String },
    #[error("failed to write {path}: {detail}")]
    Write { path: String, detail: String },
}

fn write(path: &Path, text: &str) -> Result<PathBuf, ScaffoldError> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent).map_err(|error| ScaffoldError::Write {
            path: parent.display().to_string(),
            detail: error.to_string(),
        })?;
    }
    std::fs::write(path, text).map_err(|error| ScaffoldError::Write {
        path: path.display().to_string(),
        detail: error.to_string(),
    })?;
    Ok(path.to_path_buf())
}

pub fn scaffold(directory: &Path, name: &str) -> Result<Vec<PathBuf>, ScaffoldError> {
    if name.trim().is_empty()
        || name != name.trim()
        || !plain(name)
        || !name
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || matches!(character, '-' | '_'))
    {
        return Err(ScaffoldError::Name {
            name: name.to_string(),
        });
    }
    let lib = name.replace('-', "_");
    if !lib
        .chars()
        .next()
        .is_some_and(|first| first.is_ascii_alphabetic() || first == '_')
    {
        return Err(ScaffoldError::Name {
            name: name.to_string(),
        });
    }
    if directory.exists() {
        if !directory.is_dir() {
            return Err(ScaffoldError::Occupied {
                path: directory.display().to_string(),
            });
        }
        let mut entries = std::fs::read_dir(directory).map_err(|error| ScaffoldError::Write {
            path: directory.display().to_string(),
            detail: error.to_string(),
        })?;
        if entries.next().is_some() {
            return Err(ScaffoldError::Occupied {
                path: directory.display().to_string(),
            });
        }
    }
    let manifest = Manifest {
        name: name.to_string(),
        version: 1,
        wasm: format!("{lib}.wasm"),
        limits: Limits {
            fuel: 1_000_000_000,
            memory_bytes: 1 << 28,
        },
        capabilities: Capabilities {
            channel: true,
            transform: false,
            measure: false,
        },
        parameters: Parameters {
            channel: vec![Parameter {
                name: "gain".to_string(),
                default: 1.0,
                minimum: 0.0,
                maximum: 64.0,
            }],
            transform: Vec::new(),
            measure: Vec::new(),
        },
        digest: None,
    };
    let manifest_text =
        toml::to_string_pretty(&manifest).map_err(|error| ScaffoldError::Write {
            path: directory.display().to_string(),
            detail: error.to_string(),
        })?;
    let cargo_text = CARGO
        .replace("__PACKAGE__", &format!("grana-plugin-{name}"))
        .replace("__LIB__", &lib);
    Ok(vec![
        write(
            &directory.join(format!("{name}.plugin.toml")),
            &manifest_text,
        )?,
        write(&directory.join("Cargo.toml"), &cargo_text)?,
        write(&directory.join("src/lib.rs"), GUEST)?,
        write(&directory.join("wit/plugin.wit"), WIT)?,
        write(&directory.join(".gitignore"), "target/\n")?,
    ])
}
