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
    for file in &files {
        let neuron = grana_interop::Neuron::read(file).map_err(|error| {
            Error::failed(error.to_string())
                .coded(Code::Input)
                .with_hint(Some("check the SWC records and parent links"))
        })?;
        let name = file
            .file_stem()
            .and_then(|stem| stem.to_str())
            .unwrap_or_default();
        table.push([
            name.to_string(),
            neuron.nodes().to_string(),
            format!("{:.3}", neuron.length()),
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
    let noun = crate::format::noun(files.len(), "neuron");
    Ok(format!("morph {noun}\n{}", table.render()))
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
            collect(&entry.path(), files)?;
        }
        return Ok(());
    }
    if path
        .extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| extension.eq_ignore_ascii_case("swc"))
    {
        files.push(path.to_path_buf());
        return Ok(());
    }
    Err(Error::invalid_hint(
        format!("morph reads SWC files, not {}", path.display()),
        "pass an .swc file or a folder that contains .swc files",
    ))
}
