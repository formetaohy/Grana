use std::path::Path;

use crate::bdv::FORMAT_ID;
use crate::bdv::image::{probe, resolve};
use crate::core::model::CheckReport;
use crate::validate::{Findings, failed_format_report};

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
    findings.performed(
        "every view setup and timepoint has its HDF5 dataset at every stored resolution level",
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
    for setup in &data.setups {
        let voxel = setup.voxel.unwrap_or([1.0, 1.0, 1.0]);
        for time in &data.timepoints {
            let mut level = 0usize;
            loop {
                let name = format!("t{time:05}/s{:02}/{level}/cells", setup.id);
                match probe(&file, &hdf5_path, &name) {
                    Ok(Some(_)) => level += 1,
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
                        }
                        break;
                    }
                    Err(error) => {
                        findings.error("bad_dataset", error.to_string(), None);
                        break;
                    }
                }
            }
            if data.registrations.is_empty() {
                continue;
            }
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
    findings.finish()
}
