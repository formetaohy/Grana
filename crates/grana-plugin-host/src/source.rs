use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

use flate2::read::GzDecoder;
use grana_plugin_api::Manifest;

use crate::registry::PluginError;

const PACKAGE_LIMIT: u64 = 512 << 20;

pub(crate) struct TempDir(PathBuf);

impl TempDir {
    fn new(kind: &str) -> Result<Self, PluginError> {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|error| PluginError::Source {
                origin: kind.to_string(),
                detail: error.to_string(),
            })?
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "grana-plugin-{kind}-{}-{nanos}",
            std::process::id()
        ));
        fs::create_dir_all(&path).map_err(|error| PluginError::Source {
            origin: path.display().to_string(),
            detail: error.to_string(),
        })?;
        Ok(Self(path))
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

pub(crate) struct Resolved {
    pub(crate) path: PathBuf,
    pub(crate) remote: bool,
    _temp: Option<TempDir>,
}

pub(crate) fn resolve(source: &str) -> Result<Resolved, PluginError> {
    if let Some(url) = source.strip_prefix("git+") {
        return clone_git(url);
    }
    if source.starts_with("http://")
        || source.starts_with("https://")
        || source.starts_with("s3://")
    {
        return fetch_url(source);
    }
    let path = PathBuf::from(source);
    if path.is_file() && !source.ends_with(Manifest::EXTENSION) {
        let bytes = fs::read(&path).map_err(|error| PluginError::Source {
            origin: source.to_string(),
            detail: error.to_string(),
        })?;
        if bytes.starts_with(&[0x1f, 0x8b]) {
            let temp = TempDir::new("archive")?;
            extract(&bytes, temp.path()).map_err(|detail| PluginError::Source {
                origin: source.to_string(),
                detail,
            })?;
            let manifest = find_manifest(temp.path()).map_err(|error| PluginError::Source {
                origin: source.to_string(),
                detail: error.to_string(),
            })?;
            return Ok(Resolved {
                path: manifest,
                remote: false,
                _temp: Some(temp),
            });
        }
    }
    Ok(Resolved {
        path,
        remote: false,
        _temp: None,
    })
}

pub(crate) fn download(url: &str) -> Result<Vec<u8>, PluginError> {
    let client = grana_net::Client::shared();
    let fetched = client
        .get(url, None)
        .map_err(|error| PluginError::Source {
            origin: url.to_string(),
            detail: error.to_string(),
        })?
        .ok_or_else(|| PluginError::Source {
            origin: url.to_string(),
            detail: "was not found".to_string(),
        })?;
    Ok(fetched.bytes)
}

pub(crate) fn maybe_download(url: &str) -> Result<Option<Vec<u8>>, PluginError> {
    let client = grana_net::Client::shared();
    let fetched = client.get(url, None).map_err(|error| PluginError::Source {
        origin: url.to_string(),
        detail: error.to_string(),
    })?;
    Ok(fetched.map(|fetched| fetched.bytes))
}

fn fetch_url(url: &str) -> Result<Resolved, PluginError> {
    let clean = url.split(['?', '#']).next().unwrap_or(url);
    let bytes = download(url)?;
    if clean.to_ascii_lowercase().ends_with(Manifest::EXTENSION) {
        let temp = TempDir::new("manifest")?;
        let name = clean
            .rsplit('/')
            .next()
            .filter(|name| !name.is_empty())
            .unwrap_or("plugin.plugin.toml");
        let manifest_path = temp.path().join(name);
        fs::write(&manifest_path, &bytes).map_err(|error| PluginError::Source {
            origin: url.to_string(),
            detail: error.to_string(),
        })?;
        let manifest = Manifest::read(&manifest_path)?;
        let base = clean
            .rsplit_once('/')
            .map(|(base, _)| format!("{base}/"))
            .unwrap_or_default();
        let wasm_url = format!("{base}{}", manifest.wasm);
        let wasm = download(&wasm_url)?;
        fs::write(temp.path().join(&manifest.wasm), wasm).map_err(|error| PluginError::Source {
            origin: url.to_string(),
            detail: error.to_string(),
        })?;
        let signature_url = format!("{base}{}", crate::trust::SIGNATURE_FILE);
        if let Some(signature) = maybe_download(&signature_url)? {
            fs::write(temp.path().join(crate::trust::SIGNATURE_FILE), signature).map_err(
                |error| PluginError::Source {
                    origin: url.to_string(),
                    detail: error.to_string(),
                },
            )?;
        }
        return Ok(Resolved {
            path: manifest_path,
            remote: true,
            _temp: Some(temp),
        });
    }
    let temp = TempDir::new("archive")?;
    if !bytes.starts_with(&[0x1f, 0x8b]) {
        return Err(PluginError::Source {
            origin: url.to_string(),
            detail: "is neither a .plugin.toml manifest nor a gzip plugin archive".to_string(),
        });
    }
    extract(&bytes, temp.path()).map_err(|detail| PluginError::Source {
        origin: url.to_string(),
        detail,
    })?;
    let manifest = find_manifest(temp.path()).map_err(|error| PluginError::Source {
        origin: url.to_string(),
        detail: error.to_string(),
    })?;
    Ok(Resolved {
        path: manifest,
        remote: true,
        _temp: Some(temp),
    })
}

fn clone_git(url: &str) -> Result<Resolved, PluginError> {
    let temp = TempDir::new("git")?;
    let repo = temp.path().join("repo");
    let output = Command::new("git")
        .args(["clone", "--depth", "1", "--"])
        .arg(url)
        .arg(&repo)
        .output()
        .map_err(|error| PluginError::Source {
            origin: url.to_string(),
            detail: format!("failed to run git: {error}"),
        })?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        return Err(PluginError::Source {
            origin: url.to_string(),
            detail: format!("git clone failed: {stderr}"),
        });
    }
    let manifest = find_manifest(&repo).map_err(|error| PluginError::Source {
        origin: url.to_string(),
        detail: error.to_string(),
    })?;
    Ok(Resolved {
        path: manifest,
        remote: true,
        _temp: Some(temp),
    })
}

fn find_manifest(directory: &Path) -> Result<PathBuf, PluginError> {
    let found = crate::registry::manifest_files(directory)?;
    match found.as_slice() {
        [only] => Ok(only.clone()),
        [] => {
            let mut folders = Vec::new();
            let entries = fs::read_dir(directory).map_err(|error| PluginError::Source {
                origin: directory.display().to_string(),
                detail: error.to_string(),
            })?;
            for entry in entries {
                let entry = entry.map_err(|error| PluginError::Source {
                    origin: directory.display().to_string(),
                    detail: error.to_string(),
                })?;
                if entry.path().is_dir() {
                    folders.push(entry.path());
                }
            }
            match folders.as_slice() {
                [only] => find_manifest(only),
                _ => Err(PluginError::package(directory, "holds no plugin manifest")),
            }
        }
        _ => Err(PluginError::package(
            directory,
            format!("holds {} plugin manifests instead of one", found.len()),
        )),
    }
}

fn extract(bytes: &[u8], destination: &Path) -> Result<(), String> {
    let mut archive = tar::Archive::new(GzDecoder::new(bytes));
    let entries = archive
        .entries()
        .map_err(|error| format!("failed to read the archive: {error}"))?;
    let mut total = 0u64;
    for entry in entries {
        let mut entry =
            entry.map_err(|error| format!("failed to read an archive entry: {error}"))?;
        let path = entry
            .path()
            .map_err(|error| format!("an archive entry has no usable path: {error}"))?;
        let mut clean = PathBuf::new();
        for component in path.components() {
            match component {
                Component::Normal(part) => clean.push(part),
                Component::CurDir => {}
                _ => {
                    return Err(format!(
                        "the archive entry {} leaves the package folder",
                        path.display()
                    ));
                }
            }
        }
        if clean.as_os_str().is_empty() {
            continue;
        }
        let kind = entry.header().entry_type();
        let target = destination.join(&clean);
        if kind.is_dir() {
            fs::create_dir_all(&target).map_err(|error| error.to_string())?;
            continue;
        }
        if !kind.is_file() {
            return Err(format!(
                "the archive entry {} is not a regular file",
                clean.display()
            ));
        }
        let size = entry
            .header()
            .size()
            .map_err(|error| format!("an archive entry carries no size: {error}"))?;
        total = total
            .checked_add(size)
            .ok_or_else(|| "the archive is too large".to_string())?;
        if total > PACKAGE_LIMIT {
            return Err("the archive exceeds the package size limit".to_string());
        }
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent).map_err(|error| error.to_string())?;
        }
        let mut file = fs::File::create(&target).map_err(|error| error.to_string())?;
        let copied = io::copy(&mut entry, &mut file).map_err(|error| error.to_string())?;
        if copied != size {
            return Err(format!(
                "the archive entry {} is truncated",
                clean.display()
            ));
        }
    }
    Ok(())
}
