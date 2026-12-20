use std::path::Path;

use crate::core::model::CheckReport;
use crate::ims::FORMAT_ID;
use crate::ims::image::Document;
use crate::validate::{Findings, failed_format_report};

pub(crate) fn check(path: &Path) -> CheckReport {
    let mut findings = Findings::new(path, FORMAT_ID);
    findings.performed(
        "Imaris HDF5 DataSet levels, time points, channels, sample types and storage ranges parsed",
    );
    if let Err(error) = Document::open(path) {
        return failed_format_report(path, FORMAT_ID, &error);
    }
    findings.finish()
}
