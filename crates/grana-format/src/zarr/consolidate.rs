use std::collections::BTreeMap;
use std::path::Path;

use serde_json::Value;

pub(crate) fn refresh(root: &Path) -> Result<(), String> {
    let metadata_path = root.join("zarr.json");
    if !metadata_path.is_file() {
        return Ok(());
    }
    let mut nodes = BTreeMap::new();
    walk(root, root, &mut nodes)?;
    let text = std::fs::read_to_string(&metadata_path).map_err(|error| {
        format!(
            "failed to read {} to consolidate metadata: {error}",
            metadata_path.display()
        )
    })?;
    let mut document: Value = serde_json::from_str(&text).map_err(|error| {
        format!(
            "failed to parse {} to consolidate metadata: {error}",
            metadata_path.display()
        )
    })?;
    let Some(object) = document.as_object_mut() else {
        return Err(format!(
            "the root metadata {} is not a json object",
            metadata_path.display()
        ));
    };
    let metadata = nodes
        .into_iter()
        .collect::<serde_json::Map<String, Value>>();
    object.insert(
        "consolidated_metadata".to_string(),
        serde_json::json!({
            "kind": "inline",
            "must_understand": false,
            "metadata": metadata,
        }),
    );
    let bytes = serde_json::to_vec(&document).map_err(|error| error.to_string())?;
    grana_file::write(&metadata_path, &bytes).map_err(|error| {
        format!(
            "failed to write {} with consolidated metadata: {error}",
            metadata_path.display()
        )
    })
}

fn walk(root: &Path, directory: &Path, nodes: &mut BTreeMap<String, Value>) -> Result<(), String> {
    let entries = std::fs::read_dir(directory).map_err(|error| {
        format!(
            "failed to read {} to consolidate metadata: {error}",
            directory.display()
        )
    })?;
    for entry in entries {
        let entry = entry.map_err(|error| error.to_string())?;
        let path = entry.path();
        let kind = entry.file_type().map_err(|error| error.to_string())?;
        if kind.is_dir() {
            walk(root, &path, nodes)?;
            continue;
        }
        if !kind.is_file() || path.file_name().and_then(|name| name.to_str()) != Some("zarr.json") {
            continue;
        }
        if path == root.join("zarr.json") {
            continue;
        }
        let Some(parent) = path.parent() else {
            continue;
        };
        let relative = parent
            .strip_prefix(root)
            .map_err(|_| format!("{} lies outside the dataset", path.display()))?
            .to_string_lossy()
            .replace('\\', "/");
        if relative.is_empty() {
            continue;
        }
        let text = std::fs::read_to_string(&path).map_err(|error| {
            format!(
                "failed to read {} to consolidate metadata: {error}",
                path.display()
            )
        })?;
        let document: Value = serde_json::from_str(&text).map_err(|error| {
            format!(
                "failed to parse {} to consolidate metadata: {error}",
                path.display()
            )
        })?;
        nodes.insert(relative, document);
    }
    Ok(())
}
