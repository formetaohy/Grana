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

pub(crate) fn verify(root: &Path) -> Result<bool, String> {
    let metadata_path = root.join("zarr.json");
    if !metadata_path.is_file() {
        return Ok(false);
    }
    let text = std::fs::read_to_string(&metadata_path).map_err(|error| {
        format!(
            "failed to read {} to verify consolidated metadata: {error}",
            metadata_path.display()
        )
    })?;
    let document: Value = serde_json::from_str(&text).map_err(|error| {
        format!(
            "failed to parse {} to verify consolidated metadata: {error}",
            metadata_path.display()
        )
    })?;
    let Some(consolidated) = document.get("consolidated_metadata") else {
        return Ok(false);
    };
    let recorded = consolidated
        .get("metadata")
        .and_then(Value::as_object)
        .ok_or_else(|| {
            format!(
                "the consolidated metadata in {} carries no metadata map",
                metadata_path.display()
            )
        })?;
    let mut nodes = BTreeMap::new();
    walk(root, root, &mut nodes)?;
    for (relative, actual) in &nodes {
        let Some(held) = recorded.get(relative) else {
            return Err(format!(
                "the consolidated metadata misses `{relative}`; re-run the command that wrote the dataset to refresh consolidated metadata"
            ));
        };
        let content = match held {
            Value::Object(object) if object.contains_key("consolidated_metadata") => {
                let mut copy = object.clone();
                copy.remove("consolidated_metadata");
                Value::Object(copy)
            }
            other => other.clone(),
        };
        if &content != actual {
            return Err(format!(
                "the consolidated metadata entry `{relative}` differs from {relative}/zarr.json; re-run the command that wrote the dataset to refresh consolidated metadata"
            ));
        }
    }
    for key in recorded.keys() {
        if !nodes.contains_key(key) {
            return Err(format!(
                "the consolidated metadata lists `{key}`, but {key}/zarr.json does not exist; re-run the command that wrote the dataset to refresh consolidated metadata"
            ));
        }
    }
    Ok(true)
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
