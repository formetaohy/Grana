use std::path::Path;

use grana_volume::VoxelFormat;

use crate::core::model::CheckReport;
use crate::ims::FORMAT_ID;
use crate::ims::image::Document;
use crate::ims::image::{data_path, numbered};
use crate::ims::plane::voxel_format;
use crate::ims::store::Store;
use crate::validate::{Findings, failed_format_report};

fn missing_grid(held: &[u32], expected: &[u32]) -> Vec<u32> {
    expected
        .iter()
        .copied()
        .filter(|value| !held.contains(value))
        .collect()
}

fn audit_datasets(
    path: &Path,
    store: &Store,
    findings: &mut Findings,
) -> Result<(), crate::error::Error> {
    let h5 = store.h5();
    if h5.group("DataSet").is_err() {
        if h5.group("Scene8").is_ok() || h5.group("Scene").is_ok() {
            return Err(crate::error::Error::unsupported(
                crate::error::Format::Ims,
                path,
                "an Imaris scene file without image data holds objects but no image; open the .ims image the objects were made on",
            ));
        }
        return Err(crate::error::Error::metadata(
            crate::error::Format::Ims,
            path,
            "no DataSet group: not an Imaris 5 file, or the file is truncated",
        ));
    }
    let mut level_ids = numbered(
        &h5.group("DataSet")
            .and_then(|group| group.groups())
            .map_err(|error| {
                crate::error::Error::read(
                    crate::error::Format::Ims,
                    path,
                    format!("DataSet: {error}"),
                )
            })?,
        "ResolutionLevel",
    );
    if level_ids.is_empty() {
        return Err(crate::error::Error::metadata(
            crate::error::Format::Ims,
            path,
            "DataSet holds no `ResolutionLevel N` group",
        ));
    }
    let highest = level_ids.iter().copied().max().unwrap_or(0);
    for level in 0..=highest {
        if !level_ids.contains(&level) {
            findings.error(
                "missing_level",
                format!(
                    "{}: DataSet is missing resolution level {level} while level {highest} exists",
                    path.display()
                ),
                None,
            );
        }
    }
    level_ids.retain(|id| *id <= highest);
    let first_level = level_ids[0];
    let first_time = h5
        .group(&format!("DataSet/ResolutionLevel {first_level}"))
        .and_then(|group| group.groups())
        .map(|names| {
            numbered(&names, "TimePoint")
                .into_iter()
                .next()
                .unwrap_or(0)
        })
        .unwrap_or(0);
    let first_channel = h5
        .group(&format!(
            "DataSet/ResolutionLevel {first_level}/TimePoint {first_time}"
        ))
        .and_then(|group| group.groups())
        .map(|names| numbered(&names, "Channel").into_iter().next().unwrap_or(0))
        .unwrap_or(0);
    let reference_path = data_path(first_level, first_time, first_channel);
    let reference_format = h5
        .dataset(&reference_path)
        .ok()
        .and_then(|dataset| dataset.datatype().ok())
        .and_then(|datatype| voxel_format(&datatype))
        .map(|(format, _)| format);
    let mut reference_times: Option<Vec<u32>> = None;
    let mut reference_channels: Option<Vec<u32>> = None;
    let mut dataset_count = 0u64;
    for level in &level_ids {
        let level_path = format!("DataSet/ResolutionLevel {level}");
        let level_group = match h5.group(&level_path) {
            Ok(group) => group,
            Err(error) => {
                findings.error(
                    "missing_level",
                    format!(
                        "{}: resolution level {level} cannot be opened: {error}",
                        path.display()
                    ),
                    None,
                );
                continue;
            }
        };
        let times = match level_group.groups() {
            Ok(names) => numbered(&names, "TimePoint"),
            Err(error) => {
                findings.error(
                    "bad_dataset",
                    format!(
                        "{}: resolution level {level} cannot be listed: {error}",
                        path.display()
                    ),
                    None,
                );
                continue;
            }
        };
        if times.is_empty() {
            findings.error(
                "missing_timepoint",
                format!(
                    "{}: resolution level {level} holds no TimePoint group",
                    path.display()
                ),
                None,
            );
            continue;
        }
        if let Some(reference) = &reference_times {
            for missing in missing_grid(&times, reference) {
                findings.error(
                    "missing_timepoint",
                    format!(
                        "{}: resolution level {level} is missing timepoint {missing} present at resolution level {}",
                        path.display(),
                        level_ids[0]
                    ),
                    None,
                );
            }
            for extra in missing_grid(reference, &times) {
                findings.error(
                    "extra_timepoint",
                    format!(
                        "{}: resolution level {level} holds timepoint {extra} absent at resolution level {}",
                        path.display(),
                        level_ids[0]
                    ),
                    None,
                );
            }
        } else {
            reference_times = Some(times.clone());
        }
        for time in &times {
            let time_path = format!("{level_path}/TimePoint {time}");
            let channels = match h5.group(&time_path).and_then(|group| group.groups()) {
                Ok(names) => numbered(&names, "Channel"),
                Err(error) => {
                    findings.error(
                        "bad_dataset",
                        format!(
                            "{}: `{time_path}` cannot be listed: {error}",
                            path.display()
                        ),
                        None,
                    );
                    continue;
                }
            };
            if channels.is_empty() {
                findings.error(
                    "missing_channel",
                    format!("{}: `{time_path}` holds no Channel group", path.display()),
                    None,
                );
                continue;
            }
            if let Some(reference) = &reference_channels {
                for missing in missing_grid(&channels, reference) {
                    findings.error(
                        "missing_channel",
                        format!(
                            "{}: `{time_path}` is missing channel {missing} present at `{reference_path}`",
                            path.display()
                        ),
                        None,
                    );
                }
                for extra in missing_grid(reference, &channels) {
                    findings.error(
                        "extra_channel",
                        format!(
                            "{}: `{time_path}` holds channel {extra} absent at `{reference_path}`",
                            path.display()
                        ),
                        None,
                    );
                }
            } else {
                reference_channels = Some(channels.clone());
            }
            for channel in &channels {
                let path_in_file = data_path(*level, *time, *channel);
                let dataset = match h5.dataset(&path_in_file) {
                    Ok(dataset) => dataset,
                    Err(_) => {
                        findings.error(
                            "missing_dataset",
                            format!(
                                "{}: missing dataset `{path_in_file}` (resolution level {level}, timepoint {time}, channel {channel})",
                                path.display()
                            ),
                            None,
                        );
                        continue;
                    }
                };
                let shape = match dataset.shape() {
                    Ok(shape) => shape,
                    Err(error) => {
                        findings.error(
                            "bad_dataset",
                            format!(
                                "{}: `{path_in_file}` shape cannot be read: {error}",
                                path.display()
                            ),
                            None,
                        );
                        continue;
                    }
                };
                if !matches!(shape.as_slice(), [_, _, _] | [_, _]) {
                    findings.error(
                        "bad_shape",
                        format!(
                            "{}: `{path_in_file}` has shape {shape:?}, expected (z, y, x) or (y, x)",
                            path.display()
                        ),
                        None,
                    );
                    continue;
                }
                let datatype = match dataset.datatype() {
                    Ok(datatype) => datatype,
                    Err(error) => {
                        findings.error(
                            "bad_dataset",
                            format!(
                                "{}: `{path_in_file}` sample type cannot be read: {error}",
                                path.display()
                            ),
                            None,
                        );
                        continue;
                    }
                };
                let Some((format, _)) = voxel_format(&datatype) else {
                    findings.error(
                        "unsupported_voxel_type",
                        format!(
                            "{}: `{path_in_file}` stores the unsupported sample type {datatype}",
                            path.display()
                        ),
                        None,
                    );
                    continue;
                };
                if let Some(expected) = reference_format
                    && format != expected
                {
                    findings.error(
                        "sample_type_mismatch",
                        format!(
                            "{}: `{path_in_file}` stores {format:?} where `{reference_path}` stores {expected:?}",
                            path.display()
                        ),
                        None,
                    );
                }
                dataset_count += 1;
            }
        }
    }
    findings.performed(format!(
        "resolution level, timepoint and channel grid checked: {dataset_count} datasets, sample type {}",
        reference_format
            .map_or_else(|| "unknown".to_string(), |format: VoxelFormat| format!("{format:?}"))
    ));
    Ok(())
}

pub(crate) fn check(path: &Path) -> CheckReport {
    let mut findings = Findings::new(path, FORMAT_ID);
    findings.performed(
        "Imaris HDF5 DataSet levels, time points, channels, sample types and storage ranges parsed",
    );
    findings.performed(
        "every resolution level, timepoint and channel dataset exists with the declared shape and sample type",
    );
    findings.performed(
        "every contiguous or chunked HDF5 plane dataset lies inside the file with aligned chunk offsets and in-range byte addresses",
    );
    let store = match Store::open(path) {
        Ok(store) => store,
        Err(error) => return failed_format_report(path, FORMAT_ID, &error),
    };
    if let Err(error) = audit_datasets(path, &store, &mut findings) {
        report_error(&mut findings, &error);
    }
    if let Err(error) = Document::open(path) {
        report_error(&mut findings, &error);
    }
    findings.finish()
}

fn report_error(findings: &mut Findings, error: &crate::error::Error) {
    match error {
        crate::error::Error::Unsupported { .. } => {
            findings.warning("unsupported", error.to_string(), None);
        }
        crate::error::Error::Metadata { detail, .. } => {
            let code = if detail.contains("sample type") {
                "sample_type_mismatch"
            } else if detail.contains("missing") || detail.contains("not found") {
                "missing_dataset"
            } else if detail.contains("truncated") || detail.contains("past the end") {
                "truncated"
            } else {
                "open_failed"
            };
            findings.error(code, error.to_string(), None);
        }
        _ => findings.error("open_failed", error.to_string(), None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn workspace(name: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!(
            "grana-ims-check-{name}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        root
    }

    fn fixture(name: &str, levels: &[(u32, &[u32], bool)]) -> PathBuf {
        let root = workspace(name);
        let path = root.join("data.ims");
        let mut builder = hdf5_pure::FileBuilder::new();
        let mut data_set = builder.create_group("DataSet");
        for (level, times, float) in levels {
            let mut level_group = data_set.create_group(&format!("ResolutionLevel {level}"));
            for time in *times {
                let mut time_group = level_group.create_group(&format!("TimePoint {time}"));
                let mut channel_group = time_group.create_group("Channel 0");
                let values: Vec<u16> = (0..8).map(|value| value + 1).collect();
                let data = channel_group.create_dataset("Data");
                if *float {
                    let values: Vec<f32> = values.iter().map(|value| *value as f32).collect();
                    data.with_f32_data(&values);
                } else {
                    data.with_u16_data(&values);
                }
                data.with_shape(&[2, 2, 2]);
                time_group.add_group(channel_group.finish());
                level_group.add_group(time_group.finish());
            }
            data_set.add_group(level_group.finish());
        }
        builder.add_group(data_set.finish());
        builder.write(&path).unwrap();
        path
    }

    #[test]
    fn ims_check_reports_missing_levels_and_sample_type_differences() {
        let path = fixture("grid", &[(0, &[0, 1], false), (2, &[0], false)]);
        let report = check(&path);
        assert!(!report.ok, "{:?}", report.findings);
        assert!(
            report.findings.iter().any(|finding| {
                finding.code == "missing_level" && finding.message.contains("level 1")
            }),
            "{:?}",
            report.findings
        );
        assert!(
            report.findings.iter().any(|finding| {
                finding.code == "missing_timepoint" && finding.message.contains("timepoint 1")
            }),
            "{:?}",
            report.findings
        );
        let _ = std::fs::remove_dir_all(path.parent().unwrap());

        let path = fixture("sample-type", &[(0, &[0], false), (1, &[0], true)]);
        let report = check(&path);
        assert!(!report.ok, "{:?}", report.findings);
        let mismatch = report
            .findings
            .iter()
            .find(|finding| finding.code == "sample_type_mismatch")
            .expect("the differing storage sample type is reported");
        assert!(mismatch.message.contains("F32"), "{}", mismatch.message);
        assert!(mismatch.message.contains("U16"), "{}", mismatch.message);
        let _ = std::fs::remove_dir_all(path.parent().unwrap());

        let path = fixture("valid-grid", &[(0, &[0, 1], false), (1, &[0, 1], false)]);
        let report = check(&path);
        assert!(report.ok, "{:?}", report.findings);
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn ims_check_accepts_the_corpus_file_and_rejects_a_truncated_copy() {
        let source =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/data/imaris_convallaria.ims");
        let report = check(&source);
        assert!(report.ok, "{:?}", report.findings);
        assert!(report.checks_performed.len() >= 3);
        let root = workspace("corpus");
        let bytes = std::fs::read(&source).unwrap();
        let truncated = root.join("truncated.ims");
        std::fs::write(&truncated, &bytes[..bytes.len() / 2]).unwrap();
        let report = check(&truncated);
        assert!(!report.ok);
        let _ = std::fs::remove_dir_all(&root);
    }
}
