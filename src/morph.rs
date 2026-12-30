use std::path::{Path, PathBuf};

use crate::command::MorphArgs;
use crate::{Code, Error};

pub(crate) fn run(arguments: MorphArgs) -> Result<String, Error> {
    let mut files = Vec::new();
    for input in &arguments.input {
        collect(input, &mut files)?;
    }
    files.sort();
    files.dedup();
    if files.is_empty() {
        return Err(Error::invalid_hint(
            "morph found no SWC reconstruction",
            "pass an .swc file or a folder that contains .swc files",
        ));
    }
    let mut table = crate::format::Table::new(&[
        "neuron",
        "nodes",
        "length_um",
        "diameter_um",
        "tips",
        "branches",
        "junctions",
        "stems",
    ]);
    let mut csv = grana_measure::csv::line(&[
        "neuron",
        "nodes",
        "length_um",
        "diameter_um",
        "tips",
        "branches",
        "junctions",
        "stems",
    ]);
    let mut stem_counts = std::collections::HashMap::new();
    for file in &files {
        let stem = file
            .file_stem()
            .and_then(|stem| stem.to_str())
            .unwrap_or_default()
            .to_string();
        *stem_counts.entry(stem).or_insert(0usize) += 1;
    }
    let mut rows = 0usize;
    for file in &files {
        let neurons = grana_interop::Neuron::read(file).map_err(|error| {
            Error::failed(error.to_string())
                .coded(Code::Input)
                .with_hint(Some("check the SWC records and parent links"))
        })?;
        let stem = file
            .file_stem()
            .and_then(|stem| stem.to_str())
            .unwrap_or_default();
        let base = if stem_counts.get(stem).copied().unwrap_or(0) > 1 {
            let parent = file
                .parent()
                .and_then(Path::file_name)
                .and_then(|name| name.to_str())
                .unwrap_or_default();
            format!("{parent}/{stem}")
        } else {
            stem.to_string()
        };
        for (index, neuron) in neurons.iter().enumerate() {
            let name = match neurons.len() > 1 {
                true => format!("{base}#{}", index + 1),
                false => base.clone(),
            };
            let name = name.as_str();
            table.push([
                name.to_string(),
                neuron.nodes().to_string(),
                format!("{:.3}", neuron.length()),
                format!("{:.3}", neuron.diameter()),
                neuron.tips().to_string(),
                neuron.branches().to_string(),
                neuron.junctions().to_string(),
                neuron.stems().to_string(),
            ]);
            csv.push_str(&grana_measure::csv::line(&[
                name,
                &neuron.nodes().to_string(),
                &format!("{:.3}", neuron.length()),
                &format!("{:.3}", neuron.diameter()),
                &neuron.tips().to_string(),
                &neuron.branches().to_string(),
                &neuron.junctions().to_string(),
                &neuron.stems().to_string(),
            ]));
            rows += 1;
        }
    }
    if let Some(path) = &arguments.csv {
        grana_file::write(path, csv.as_bytes()).map_err(|error| {
            Error::hinted(
                format!("failed to write {}: {error}", path.display()),
                "choose a writable csv output path",
            )
            .coded(Code::Output)
        })?;
    }
    let noun = crate::format::noun(rows, "neuron");
    Ok(format!("morph {noun}\n{}", table.render()))
}

fn is_swc(path: &Path) -> bool {
    path.extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| extension.eq_ignore_ascii_case("swc"))
}

fn collect(path: &Path, files: &mut Vec<PathBuf>) -> Result<(), Error> {
    if path.is_dir() {
        let mut entries = std::fs::read_dir(path)
            .map_err(|error| {
                Error::failed(format!("failed to read {}: {error}", path.display()))
                    .coded(Code::Input)
            })?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|error| {
                Error::failed(format!("failed to read {}: {error}", path.display()))
                    .coded(Code::Input)
            })?;
        entries.sort_by_key(|entry| entry.file_name());
        for entry in entries {
            let child = entry.path();
            if child.is_dir() {
                if entry.file_name().to_string_lossy().starts_with('.') {
                    continue;
                }
                collect(&child, files)?;
            } else if is_swc(&child) {
                files.push(child);
            }
        }
        return Ok(());
    }
    if is_swc(path) {
        files.push(path.to_path_buf());
        return Ok(());
    }
    Err(Error::invalid_hint(
        format!("morph reads SWC files, not {}", path.display()),
        "pass an .swc file or a folder that contains .swc files",
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn directory_collection_skips_non_swc_and_hidden_entries() {
        let root = std::env::temp_dir().join(format!(
            "grana-morph-collect-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock")
                .as_nanos()
        ));
        std::fs::create_dir_all(root.join("a")).unwrap();
        std::fs::create_dir_all(root.join(".hidden")).unwrap();
        grana_file::write(
            &root.join("a/one.swc"),
            b"1 3 0 0 0 1 -1
",
        )
        .unwrap();
        grana_file::write(
            &root.join("notes.toml"),
            b"x = 1
",
        )
        .unwrap();
        grana_file::write(
            &root.join(".hidden/two.swc"),
            b"1 3 0 0 0 1 -1
",
        )
        .unwrap();
        let mut files = Vec::new();
        collect(&root, &mut files).unwrap();
        assert_eq!(files.len(), 1);
        assert!(files[0].ends_with("one.swc"));
        assert!(collect(&root.join("notes.toml"), &mut files).is_err());
        std::fs::remove_dir_all(&root).unwrap();
    }
}
