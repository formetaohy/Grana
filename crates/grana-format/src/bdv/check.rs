use std::path::Path;

use hdf5_pure::{ChunkIndex, Layout};

use crate::bdv::FORMAT_ID;
use crate::bdv::image::{probe, resolve, voxel_format};
use crate::core::model::CheckReport;
use crate::validate::{Findings, failed_format_report};
use grana_volume::VoxelFormat;

type LevelShape = ([u32; 3], VoxelFormat);
type TimepointLevels = (u32, Vec<LevelShape>);

fn check_storage(
    file: &hdf5_pure::File,
    hdf5_path: &Path,
    name: &str,
    file_len: u64,
    findings: &mut Findings,
) {
    let dataset = match file.dataset(name) {
        Ok(dataset) => dataset,
        Err(error) => {
            findings.error(
                "bad_dataset",
                format!("the dataset `{name}` cannot be opened: {error}"),
                None,
            );
            return;
        }
    };
    let shape = match dataset.shape() {
        Ok(shape) => shape,
        Err(error) => {
            findings.error(
                "bad_dataset",
                format!("the dataset `{name}` shape cannot be read: {error}"),
                None,
            );
            return;
        }
    };
    match dataset.layout() {
        Ok(Layout::Contiguous {
            address: Some(address),
            size,
        }) => {
            if address.checked_add(size).is_none_or(|end| end > file_len) {
                findings.error(
                    "truncated",
                    format!(
                        "the dataset `{name}` stores {size} contiguous bytes at offset {address}, beyond the {file_len}-byte file `{}`",
                        hdf5_path.display()
                    ),
                    Some(address),
                );
            }
        }
        Ok(Layout::Contiguous {
            address: None,
            size,
        }) if size > 0 => findings.error(
            "missing_chunks",
            format!(
                "the dataset `{name}` declares {size} bytes but its contiguous storage is not allocated"
            ),
            None,
        ),
        Ok(Layout::Chunked {
            chunk_shape,
            index,
        }) => {
            if index == ChunkIndex::BTreeV2 {
                return;
            }
            let chunks = match dataset.chunks() {
                Ok(chunks) => chunks,
                Err(error) => {
                    findings.error(
                        "bad_dataset",
                        format!("the dataset `{name}` chunk index cannot be read: {error}"),
                        None,
                    );
                    return;
                }
            };
            if chunks.is_empty() {
                findings.error(
                    "missing_chunks",
                    format!("the dataset `{name}` is chunked but holds no allocated chunk"),
                    None,
                );
                return;
            }
            for chunk in &chunks {
                let aligned = chunk.offset.len() == shape.len()
                    && chunk.offset.len() == chunk_shape.len()
                    && chunk.offset.iter().zip(&shape).zip(&chunk_shape).all(
                        |((offset, extent), edge)| {
                            *edge > 0 && *offset < *extent && offset % edge == 0
                        },
                    );
                if !aligned {
                    findings.error(
                        "bad_chunk_grid",
                        format!(
                            "the dataset `{name}` holds a chunk at offset {:?} outside its {shape:?} shape or chunk grid {chunk_shape:?}",
                            chunk.offset
                        ),
                        Some(chunk.address),
                    );
                }
                if chunk
                    .address
                    .checked_add(chunk.storage_size)
                    .is_none_or(|end| end > file_len)
                {
                    findings.error(
                        "truncated",
                        format!(
                            "the dataset `{name}` chunk at offset {:?} stores {} bytes at address {}, beyond the {file_len}-byte file `{}`",
                            chunk.offset,
                            chunk.storage_size,
                            chunk.address,
                            hdf5_path.display()
                        ),
                        Some(chunk.address),
                    );
                }
            }
        }
        Ok(Layout::Compact { .. }) => {}
        Ok(Layout::Virtual) => findings.warning(
            "unsupported_storage",
            format!("the dataset `{name}` uses virtual HDF5 storage whose sources are not checked"),
            None,
        ),
        Ok(_) => findings.warning(
            "unsupported_storage",
            format!("the dataset `{name}` uses an unknown HDF5 storage layout"),
            None,
        ),
        Err(error) => findings.error(
            "bad_dataset",
            format!("the dataset `{name}` storage layout cannot be read: {error}"),
            None,
        ),
    }
}

fn missing_levels(held: usize, expected: usize) -> String {
    (held..expected)
        .map(|level| level.to_string())
        .collect::<Vec<_>>()
        .join(", ")
}

fn check_setup_levels(setup: u32, timepoints: &[TimepointLevels], findings: &mut Findings) {
    let Some((first_time, first_levels)) = timepoints.iter().find(|(_, levels)| !levels.is_empty())
    else {
        return;
    };
    for (time, levels) in timepoints {
        if levels.len() != first_levels.len() {
            let detail = if levels.len() < first_levels.len() {
                format!(
                    "; missing level(s) {}",
                    missing_levels(levels.len(), first_levels.len())
                )
            } else {
                String::new()
            };
            findings.error(
                "level_mismatch",
                format!(
                    "view setup {setup} at timepoint {time} stores {} resolution level(s) where timepoint {first_time} stores {}{detail}",
                    levels.len(),
                    first_levels.len()
                ),
                None,
            );
        }
    }
    for (level, (first_dims, _)) in first_levels.iter().enumerate() {
        for (time, levels) in timepoints {
            if let Some((dims, _)) = levels.get(level)
                && dims != first_dims
            {
                findings.error(
                    "shape_mismatch",
                    format!(
                        "view setup {setup} level {level} at timepoint {time} measures {}x{}x{} where timepoint {first_time} measures {}x{}x{}",
                        dims[0], dims[1], dims[2], first_dims[0], first_dims[1], first_dims[2]
                    ),
                    None,
                );
            }
        }
        if level > 0
            && let Some((previous, _)) = first_levels.get(level - 1)
            && (0..3).any(|axis| first_dims[axis] > previous[axis])
        {
            findings.error(
                "level_shape",
                format!(
                    "view setup {setup} level {level} measures {}x{}x{}, larger than level {} at {}x{}x{}",
                    first_dims[0],
                    first_dims[1],
                    first_dims[2],
                    level - 1,
                    previous[0],
                    previous[1],
                    previous[2]
                ),
                None,
            );
        }
    }
}

pub(crate) fn check(path: &Path) -> CheckReport {
    let mut findings = Findings::new(path, FORMAT_ID);
    findings.performed(
        "BDV XML metadata, channel definitions, view setups, timepoints and registrations parsed",
    );
    let data = match crate::bdv::xml::parse(path) {
        Ok(data) => data,
        Err(error) => return failed_format_report(path, FORMAT_ID, &error),
    };
    let hdf5_path = resolve(path, &data);
    if !hdf5_path.is_file() {
        findings.error(
            "missing_member",
            format!(
                "the HDF5 data file `{}` named by the XML is missing",
                hdf5_path.display()
            ),
            None,
        );
        return findings.finish();
    }
    let file_len = match std::fs::metadata(&hdf5_path) {
        Ok(metadata) => metadata.len(),
        Err(error) => {
            findings.error(
                "unreadable_file",
                format!("failed to read `{}`: {error}", hdf5_path.display()),
                None,
            );
            return findings.finish();
        }
    };
    findings.performed(
        "every view setup and timepoint has an HDF5 dataset at every stored resolution level with matching shape and voxel type",
    );
    findings.performed(
        "every contiguous or chunked HDF5 dataset lies inside the HDF5 file with aligned chunk offsets and in-range byte addresses",
    );
    let file = match hdf5_pure::File::open(&hdf5_path) {
        Ok(file) => file,
        Err(error) => {
            findings.error(
                "unreadable_file",
                format!(
                    "failed to open the HDF5 data file `{}`: {error}",
                    hdf5_path.display()
                ),
                None,
            );
            return findings.finish();
        }
    };
    let reference = data
        .setups
        .first()
        .and_then(|setup| setup.voxel)
        .unwrap_or([1.0, 1.0, 1.0]);
    let mut expected_format: Option<VoxelFormat> = None;
    let mut setup_levels: Vec<(u32, Vec<LevelShape>)> = Vec::new();
    for setup in &data.setups {
        let voxel = setup.voxel.unwrap_or([1.0, 1.0, 1.0]);
        let mut timepoint_levels: Vec<TimepointLevels> = Vec::new();
        for time in &data.timepoints {
            let mut levels = Vec::new();
            let mut level = 0usize;
            while level < 64 {
                let name = format!("t{time:05}/s{:02}/{level}/cells", setup.id);
                match probe(&file, &hdf5_path, &name) {
                    Ok(Some((dims, datatype))) => {
                        let Some(format) = voxel_format(&datatype) else {
                            findings.error(
                                "unsupported_voxel_type",
                                format!(
                                    "the dataset `{name}` holds a voxel type grana cannot read"
                                ),
                                None,
                            );
                            break;
                        };
                        if let Some(expected) = expected_format {
                            if expected != format {
                                findings.error(
                                    "mixed_voxel_types",
                                    format!(
                                        "the dataset `{name}` stores {format:?} where the earlier view dataset stores {expected:?}"
                                    ),
                                    None,
                                );
                            }
                        } else {
                            expected_format = Some(format);
                        }
                        check_storage(&file, &hdf5_path, &name, file_len, &mut findings);
                        levels.push((dims, format));
                        level += 1;
                    }
                    Ok(None) => {
                        if level == 0 {
                            findings.error(
                                "missing_dataset",
                                format!(
                                    "view setup {} at timepoint {time} names no HDF5 dataset `{name}`",
                                    setup.id
                                ),
                                None,
                            );
                            break;
                        }
                        let next = format!("t{time:05}/s{:02}/{}/cells", setup.id, level + 1);
                        if matches!(probe(&file, &hdf5_path, &next), Ok(Some(_))) {
                            findings.error(
                                "level_mismatch",
                                format!(
                                    "view setup {} at timepoint {time} is missing resolution level {level} (`{name}`), but level {} exists",
                                    setup.id,
                                    level + 1
                                ),
                                None,
                            );
                            level += 1;
                            continue;
                        }
                        break;
                    }
                    Err(error) => {
                        findings.error("bad_dataset", error.to_string(), None);
                        break;
                    }
                }
            }
            timepoint_levels.push((*time, levels));
            if !data.registrations.is_empty() {
                match data.registrations.iter().find(|registration| {
                    registration.timepoint == *time && registration.setup == setup.id
                }) {
                    None => findings.error(
                        "missing_registration",
                        format!(
                            "the view at timepoint {time} setup {} carries no registration",
                            setup.id
                        ),
                        None,
                    ),
                    Some(registration) => {
                        if registration.warp(voxel, reference).is_none() {
                            findings.error(
                                "invalid_registration",
                                format!(
                                    "the registration of the view at timepoint {time} setup {} is not invertible",
                                    setup.id
                                ),
                                None,
                            );
                        }
                    }
                }
            }
        }
        check_setup_levels(setup.id, &timepoint_levels, &mut findings);
        if let Some((_, levels)) = timepoint_levels
            .iter()
            .find(|(_, levels)| !levels.is_empty())
        {
            setup_levels.push((setup.id, levels.clone()));
        }
    }
    if let Some((reference_setup, reference_levels)) = setup_levels.first() {
        for (setup, levels) in &setup_levels[1..] {
            if levels.len() != reference_levels.len() {
                let detail = if levels.len() < reference_levels.len() {
                    format!(
                        "; missing level(s) {}",
                        missing_levels(levels.len(), reference_levels.len())
                    )
                } else {
                    String::new()
                };
                findings.error(
                    "level_mismatch",
                    format!(
                        "view setup {setup} stores {} resolution level(s) where view setup {reference_setup} stores {}{detail}",
                        levels.len(),
                        reference_levels.len()
                    ),
                    None,
                );
            }
            for (level, ((dims, _), (reference_dims, _))) in
                levels.iter().zip(reference_levels).enumerate()
            {
                if dims != reference_dims {
                    findings.error(
                        "shape_mismatch",
                        format!(
                            "view setup {setup} level {level} measures {}x{}x{} where view setup {reference_setup} measures {}x{}x{}",
                            dims[0], dims[1], dims[2], reference_dims[0], reference_dims[1], reference_dims[2]
                        ),
                        None,
                    );
                }
            }
        }
    }
    findings.finish()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    use hdf5_pure::FileBuilder;

    fn workspace(name: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!(
            "grana-bdv-check-{name}-{}-{}",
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

    fn fixture(root: &Path, dims: [u32; 3], chunks: &[u64]) -> (PathBuf, PathBuf) {
        let hdf5 = root.join("data.h5");
        let xml = root.join("data.xml");
        let [x, y, z] = dims;
        let values = (0..x * y * z)
            .map(|index| (index % 251) as u16)
            .collect::<Vec<_>>();
        let mut builder = FileBuilder::new();
        let mut time = builder.create_group("t00000");
        let mut setup = time.create_group("s00");
        let mut level = setup.create_group("0");
        let dataset = level.create_dataset("cells");
        dataset.with_u16_data(&values);
        if !chunks.is_empty() {
            dataset.with_chunks(chunks);
        }
        dataset.with_shape(&[u64::from(z), u64::from(y), u64::from(x)]);
        setup.add_group(level.finish());
        time.add_group(setup.finish());
        builder.add_group(time.finish());
        builder.write(&hdf5).unwrap();
        let text = format!(
            "<SpimData><BasePath>.</BasePath><SequenceDescription><ImageLoader format=\"bdv.hdf5\"><hdf5>data.h5</hdf5></ImageLoader><ViewSetups><ViewSetup><id>0</id><name>view 0</name><size>{x} {y} {z}</size><voxelSize><size>1.0 1.0 1.0</size><unit>micrometer</unit></voxelSize><attributes><channel>0</channel></attributes></ViewSetup></ViewSetups><Timepoints type=\"range\"><first>0</first><last>0</last></Timepoints></SequenceDescription><ViewRegistrations><ViewRegistration timepoint=\"0\" setup=\"0\"><ViewTransform type=\"affine\"><affine>1 0 0 0 0 1 0 0 0 0 1 0</affine></ViewTransform></ViewRegistration></ViewRegistrations></SpimData>"
        );
        std::fs::write(&xml, text).unwrap();
        (xml, hdf5)
    }

    #[test]
    fn bdv_check_validates_chunked_storage_and_truncated_chunks() {
        let root = workspace("chunked");
        let (xml, hdf5) = fixture(&root, [16, 8, 8], &[4, 4, 8]);
        let report = check(&xml);
        assert!(report.ok, "{:?}", report.findings);
        assert!(report.checks_performed.len() >= 3);
        let bytes = std::fs::read(&hdf5).unwrap();
        std::fs::write(&hdf5, &bytes[..bytes.len() - 16]).unwrap();
        let report = check(&xml);
        assert!(!report.ok);
        assert!(
            report
                .findings
                .iter()
                .any(|finding| finding.code == "truncated"
                    || finding.code == "unreadable_file"
                    || finding.code == "bad_dataset"),
            "{:?}",
            report.findings
        );
        let _ = std::fs::remove_dir_all(&root);
    }
}
