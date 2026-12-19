use std::fs;
use std::path::Path;

use flate2::Compression;
use flate2::write::GzEncoder;
use tar::{Builder, Header};

use crate::registry::PluginError;
use crate::trust;

pub(crate) fn export(
    manifest_path: &Path,
    module_name: &str,
    output: &Path,
) -> Result<(), PluginError> {
    let directory = manifest_path.parent().ok_or_else(|| PluginError::Package {
        package: manifest_path.display().to_string(),
        detail: "has no parent folder".to_string(),
    })?;
    let manifest_name = manifest_path
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| PluginError::Package {
            package: manifest_path.display().to_string(),
            detail: "has no usable file name".to_string(),
        })?;
    let mut files = vec![
        (
            manifest_name.to_string(),
            fs::read(manifest_path)
                .map_err(|error| PluginError::io("read", manifest_path, error))?,
        ),
        (
            module_name.to_string(),
            fs::read(directory.join(module_name))
                .map_err(|error| PluginError::io("read", &directory.join(module_name), error))?,
        ),
    ];
    let signature = trust::signature_path(manifest_path);
    if signature.is_file() {
        files.push((
            trust::SIGNATURE_FILE.to_string(),
            fs::read(&signature).map_err(|error| PluginError::io("read", &signature, error))?,
        ));
    }
    let encoder = GzEncoder::new(Vec::new(), Compression::default());
    let mut builder = Builder::new(encoder);
    for (name, bytes) in &files {
        let mut header = Header::new_gnu();
        header.set_size(bytes.len() as u64);
        header.set_mode(0o644);
        header.set_mtime(0);
        header.set_cksum();
        builder
            .append_data(&mut header, name, bytes.as_slice())
            .map_err(|error| PluginError::io("write", output, error))?;
    }
    let encoder = builder
        .into_inner()
        .map_err(|error| PluginError::io("write", output, error))?;
    let bytes = encoder
        .finish()
        .map_err(|error| PluginError::io("write", output, error))?;
    if let Some(parent) = output.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent).map_err(|error| PluginError::io("create", parent, error))?;
    }
    grana_file::write(output, &bytes).map_err(|error| PluginError::io("write", output, error))
}
