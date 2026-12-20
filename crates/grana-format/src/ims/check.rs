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
    findings.performed(
        "every resolution level, timepoint and channel dataset exists with the declared shape and sample type",
    );
    findings.performed(
        "every contiguous or chunked HDF5 plane dataset lies inside the file with aligned chunk offsets and in-range byte addresses",
    );
    if let Err(error) = Document::open(path) {
        return failed_format_report(path, FORMAT_ID, &error);
    }
    findings.finish()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ims_check_accepts_the_corpus_file_and_rejects_a_truncated_copy() {
        let source =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/data/imaris_convallaria.ims");
        let report = check(&source);
        assert!(report.ok, "{:?}", report.findings);
        assert!(report.checks_performed.len() >= 3);
        let root = std::env::temp_dir().join(format!(
            "grana-ims-check-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let bytes = std::fs::read(&source).unwrap();
        let truncated = root.join("truncated.ims");
        std::fs::write(&truncated, &bytes[..bytes.len() / 2]).unwrap();
        let report = check(&truncated);
        assert!(!report.ok);
        let _ = std::fs::remove_dir_all(&root);
    }
}
