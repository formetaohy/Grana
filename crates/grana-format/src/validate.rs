use std::collections::BTreeMap;
use std::path::Path;

use crate::core::live;
use crate::core::model::{CheckReport, FileInfo, Finding, Severity};
use crate::{Error, Format};

const PER_CODE_LIMIT: usize = 20;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Depth {
    Full,
    HeadersOnly,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Summary {
    scenes: usize,
    extent: [u32; 3],
    spacing: Option<[f32; 3]>,
    channels: usize,
    channel_names: Vec<String>,
    frames: u32,
    levels: usize,
}

impl Summary {
    pub fn scenes(&self) -> usize {
        self.scenes
    }

    pub fn extent(&self) -> [u32; 3] {
        self.extent
    }

    pub fn spacing(&self) -> Option<[f32; 3]> {
        self.spacing
    }

    pub fn channels(&self) -> usize {
        self.channels
    }

    pub fn channel_names(&self) -> &[String] {
        &self.channel_names
    }

    pub fn frames(&self) -> u32 {
        self.frames
    }

    pub fn levels(&self) -> usize {
        self.levels
    }
}

#[derive(Clone, Debug)]
pub struct Report {
    format: String,
    name: String,
    summary: Option<Summary>,
    check: CheckReport,
}

impl Report {
    pub fn format(&self) -> &str {
        &self.format
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn summary(&self) -> Option<&Summary> {
        self.summary.as_ref()
    }

    pub fn check(&self) -> &CheckReport {
        &self.check
    }

    pub fn ok(&self) -> bool {
        self.check.ok
    }

    pub fn findings(&self) -> &[Finding] {
        &self.check.findings
    }

    pub fn checks(&self) -> &[String] {
        &self.check.checks_performed
    }

    pub fn acquisition(&self) -> Option<&live::Acquisition> {
        self.check.acquisition.as_ref()
    }

    pub fn repair_hint(&self) -> Option<&'static str> {
        if self.check.ok {
            return None;
        }
        if self
            .check
            .findings
            .iter()
            .any(|finding| finding.code == live::IN_PROGRESS_CODE)
        {
            return Some("wait for acquisition to finish, then rerun grana validate");
        }
        if self.check.findings.iter().any(|finding| {
            finding.severity == Severity::Error
                && (finding.code.contains("sample_type") || finding.code.contains("voxel_type"))
        }) {
            return Some(
                "re-export the image with one storage sample type across every resolution level, timepoint and channel, then rerun grana validate",
            );
        }
        if self.check.findings.iter().any(|finding| {
            finding.severity == Severity::Error
                && (finding.code.contains("level")
                    || finding.code.contains("shape_mismatch")
                    || finding.code == "missing_dataset"
                    || finding.code == "missing_timepoint"
                    || finding.code == "missing_channel"
                    || finding.code.contains("registration")
                    || finding.code == "extra_timepoint"
                    || finding.code == "extra_channel")
        }) {
            return Some(
                "re-export the complete resolution level, timepoint and channel grid from the acquisition software, then rerun grana validate",
            );
        }
        if self
            .check
            .findings
            .iter()
            .any(|finding| finding.severity == Severity::Error && finding.code.contains("missing"))
        {
            return Some(
                "copy every member file named by the metadata into one folder, then rerun grana validate",
            );
        }
        if self.check.findings.iter().any(|finding| {
            finding.severity == Severity::Error
                && (finding.code.contains("truncated")
                    || finding.code.contains("short")
                    || finding.code.contains("missing_chunks"))
        }) {
            return Some("recopy or re-export the incomplete file, then rerun grana validate");
        }
        Some("compare with a fresh copy from the instrument, or run grana inspect")
    }
}

pub(crate) struct Findings {
    report: CheckReport,
    counts: BTreeMap<String, usize>,
}

impl Findings {
    pub(crate) fn new(path: &Path, format: &str) -> Self {
        Self {
            report: CheckReport::new(path.display().to_string(), format),
            counts: BTreeMap::new(),
        }
    }

    pub(crate) fn performed(&mut self, what: impl Into<String>) {
        self.report.performed(what);
    }

    fn push(&mut self, finding: Finding) {
        let code = finding.code.clone();
        let count = self.counts.entry(code.clone()).or_insert(0);
        *count += 1;
        if *count <= PER_CODE_LIMIT {
            self.report.push(finding);
        } else if *count == PER_CODE_LIMIT + 1 {
            let message = format!("further '{code}' findings suppressed");
            let finding = match finding.severity {
                Severity::Error => Finding::error(&code, message),
                Severity::Warning => Finding::warning(&code, message),
                Severity::Info => Finding::info(&code, message),
            };
            self.report.push(finding);
        }
    }

    pub(crate) fn error(&mut self, code: &str, message: impl Into<String>, offset: Option<u64>) {
        let mut finding = Finding::error(code, message);
        if let Some(offset) = offset {
            finding = finding.at(offset);
        }
        self.push(finding);
    }

    pub(crate) fn warning(&mut self, code: &str, message: impl Into<String>, offset: Option<u64>) {
        let mut finding = Finding::warning(code, message);
        if let Some(offset) = offset {
            finding = finding.at(offset);
        }
        self.push(finding);
    }

    pub(crate) fn finish(self) -> CheckReport {
        self.report
    }
}

fn classify(detail: &str) -> &'static str {
    let detail = detail.to_ascii_lowercase();
    if detail.contains("truncated")
        || detail.contains("past the end")
        || detail.contains("ends inside")
        || detail.contains("shorter")
        || detail.contains("too short")
        || detail.contains("too small")
        || detail.contains("incomplete")
        || detail.contains("ends unexpectedly")
        || detail.contains("ended before")
        || detail.contains("outside the file")
        || detail.contains("unexpected eof")
        || detail.contains("end of file")
        || detail.contains("no chunk map")
        || detail.contains("no recoverable")
        || detail.contains("only ")
    {
        "truncated"
    } else if detail.contains("missing")
        || detail.contains("does not exist")
        || detail.contains("not found")
        || detail.contains("not stored")
        || detail.contains("not on disk")
    {
        "missing_member"
    } else if detail.contains("extension") {
        "format_mismatch"
    } else {
        "open_failed"
    }
}

pub(crate) fn failed_format_report(path: &Path, format: &str, error: &Error) -> CheckReport {
    let mut findings = Findings::new(path, format);
    match error {
        Error::Unsupported { .. } => findings.warning("unsupported", error.to_string(), None),
        _ => findings.error(classify(&error.to_string()), error.to_string(), None),
    }
    findings.finish()
}

pub(crate) fn failed_core_report(
    path: &Path,
    format: &str,
    error: &crate::core::Error,
) -> CheckReport {
    let mut findings = Findings::new(path, format);
    match error {
        crate::core::Error::Unsupported { .. } => {
            findings.warning("unsupported", error.to_string(), None)
        }
        crate::core::Error::Corrupt { detail, offset, .. } => {
            findings.error(classify(detail), error.to_string(), *offset)
        }
        crate::core::Error::Io { .. } => findings.error("io", error.to_string(), None),
        crate::core::Error::UnknownFormat { .. } => {
            findings.error("unknown_format", error.to_string(), None)
        }
        _ => findings.error("open_failed", error.to_string(), None),
    }
    findings.finish()
}

fn summary_of(info: &FileInfo) -> Option<Summary> {
    let first = info.images.first()?;
    let spacing = match (
        first.physical_size.x,
        first.physical_size.y,
        first.physical_size.z,
    ) {
        (Some(x), Some(y), Some(z)) => Some([x as f32, y as f32, z as f32]),
        _ => None,
    };
    let channels = if first.channels.is_empty() {
        first.size_c as usize
    } else {
        first.channels.len()
    };
    let channel_names = (0..channels)
        .map(|index| {
            first
                .channels
                .get(index)
                .and_then(|channel| channel.name.clone())
                .filter(|name| !name.trim().is_empty())
                .unwrap_or_else(|| format!("channel {index}"))
        })
        .collect();
    Some(Summary {
        scenes: info.images.len(),
        extent: [first.size_x, first.size_y, first.size_z],
        spacing,
        channels,
        channel_names,
        frames: first.size_t,
        levels: first.pyramid_levels as usize,
    })
}

fn check_core(path: &Path, depth: Depth) -> Result<Option<Report>, Error> {
    let registry = crate::readout::registry();
    let (reader, detection) = match registry.detect(path) {
        Ok(found) => found,
        Err(crate::core::Error::UnknownFormat { .. }) => return Ok(None),
        Err(error) => {
            return Err(Error::open(Format::Readout, path, error.to_string()));
        }
    };
    let format = detection.format_id.to_string();
    let name = reader.descriptor().name;
    let mut dataset = match reader.open(path) {
        Ok(dataset) => dataset,
        Err(error) => {
            let check = failed_core_report(path, &format, &error);
            return Ok(Some(Report {
                format,
                name,
                summary: None,
                check,
            }));
        }
    };
    let info = dataset.info();
    let summary = info.as_ref().ok().and_then(summary_of);
    let checked = match depth {
        Depth::Full => dataset.check(),
        Depth::HeadersOnly => dataset.check_headers(),
    };
    let mut check = match checked {
        Ok(report) => report,
        Err(error) => failed_core_report(path, &format, &error),
    };
    if let Ok(info) = &info {
        check.format = info.format.id.clone();
    }
    if let Some(acquisition) = live::assess_dataset(dataset.as_ref(), path) {
        live::apply_to_check(&mut check, &acquisition);
    }
    check.assurance = dataset.file_assurance();
    Ok(Some(Report {
        format,
        name,
        summary,
        check,
    }))
}

pub fn check(path: &Path) -> Result<Option<Report>, Error> {
    check_depth(path, Depth::Full)
}

pub fn check_depth(path: &Path, depth: Depth) -> Result<Option<Report>, Error> {
    if let Some(report) = check_core(path, depth)? {
        return Ok(Some(report));
    }
    let (format, name, report) = if crate::czi::is_czi(path) {
        ("czi", "Zeiss CZI image", crate::czi::check(path))
    } else if crate::nd2::is_nd2(path) {
        ("nd2", "Nikon ND2 image", crate::nd2::check(path))
    } else if crate::lif::is_lif(path) {
        ("lif", "Leica LIF image", crate::lif::check(path))
    } else if crate::ims::is_ims(path) {
        ("ims", "Imaris IMS image", crate::ims::check(path))
    } else if crate::dicom::is_dicom(path) || crate::dicom::is_directory(path) {
        (
            "dicom",
            "DICOM image or series",
            crate::dicom::check(path, depth),
        )
    } else if crate::bdv::is_bdv(path) {
        (
            "bdv",
            "BigDataViewer XML + HDF5 dataset",
            crate::bdv::check(path),
        )
    } else {
        return Ok(None);
    };
    Ok(Some(Report {
        format: format.to_string(),
        name: name.to_string(),
        summary: None,
        check: report,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn truncated_copy_of_a_real_czi_fails_validation() {
        let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/data/zeiss_tzyx.czi");
        let report = check(&source).unwrap().expect("the CZI is recognized");
        assert!(report.ok(), "{:?}", report.findings());
        assert_eq!(report.format(), "czi");
        let root = std::env::temp_dir().join(format!("grana-validate-czi-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let bytes = std::fs::read(&source).unwrap();
        let truncated = root.join("truncated.czi");
        std::fs::write(&truncated, &bytes[..bytes.len() / 2]).unwrap();
        let report = check(&truncated)
            .unwrap()
            .expect("the truncated CZI is recognized");
        assert!(!report.ok());
        assert!(report.findings().iter().any(|finding| {
            finding.severity == Severity::Error
                && (finding.code.contains("truncated") || finding.code.contains("subblock"))
        }));
        assert!(report.repair_hint().is_some());
        let _ = std::fs::remove_dir_all(&root);
    }

    fn fixture(path: &str) -> std::path::PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../..")
            .join(path)
    }

    fn workspace(name: &str) -> std::path::PathBuf {
        let root = std::env::temp_dir().join(format!(
            "grana-validate-{name}-{}-{}",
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

    #[test]
    fn real_dicom_compressed_fixtures_pass_full_checks_and_headers_only_skips_decode() {
        for name in [
            "SC_rgb_rle.dcm",
            "SC_rgb_rle_16bit.dcm",
            "SC_rgb_rle_2frame.dcm",
            "rtdose_rle_1frame.dcm",
            "SC_rgb_small_odd_jpeg.dcm",
            "SC_rgb_jpeg_dcmtk.dcm",
            "MR_small_jpeg_ls_lossless.dcm",
            "MR_small_jp2klossless.dcm",
            "JPEG-LL.dcm",
        ] {
            let path = fixture("assets/data/dicom").join(name);
            let full = check_depth(&path, Depth::Full).unwrap().unwrap();
            assert!(full.ok(), "{name}: {:?}", full.findings());
            assert_eq!(full.format(), "dicom");
            assert!(
                full.checks().iter().any(|check| check.contains("decoded")),
                "{name}: {:?}",
                full.checks()
            );
            let headers = check_depth(&path, Depth::HeadersOnly).unwrap().unwrap();
            assert!(headers.ok(), "{name}: {:?}", headers.findings());
            assert!(
                headers
                    .checks()
                    .iter()
                    .all(|check| !check.contains("decoded")),
                "{name}: {:?}",
                headers.checks()
            );
        }
    }

    #[test]
    fn real_compressed_fixture_rejects_corrupt_frame_at_fragment_offset() {
        let root = workspace("dicom-corrupt");
        let source = fixture("assets/data/dicom/SC_rgb_rle.dcm");
        let mut bytes = std::fs::read(&source).unwrap();
        bytes[1400] = 0xff;
        let path = root.join("corrupt.dcm");
        std::fs::write(&path, &bytes).unwrap();
        let headers = check_depth(&path, Depth::HeadersOnly).unwrap().unwrap();
        assert!(headers.ok(), "{:?}", headers.findings());
        let full = check_depth(&path, Depth::Full).unwrap().unwrap();
        assert!(!full.ok());
        let finding = full
            .findings()
            .iter()
            .find(|finding| finding.code == "frame_decode")
            .expect("the corrupt compressed frame is reported");
        assert_eq!(finding.offset, Some(1334));
        assert!(finding.message.contains("frame 0"), "{}", finding.message);
        assert!(full.repair_hint().is_some());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn real_hcs_plate_fixture_validates_and_locates_truncated_plane() {
        let source = fixture("assets/data/hcs/opera_zenodo7841360");
        let full = check_depth(&source, Depth::Full).unwrap().unwrap();
        assert!(full.ok(), "{:?}", full.findings());
        assert_eq!(full.format(), "opera-harmony");
        assert!(
            full.checks()
                .iter()
                .any(|check| check.contains("1 planes, 2332800 bytes")),
            "{:?}",
            full.checks()
        );
        let headers = check_depth(&source, Depth::HeadersOnly).unwrap().unwrap();
        assert!(headers.ok(), "{:?}", headers.findings());
        assert!(
            headers
                .checks()
                .iter()
                .all(|check| !check.contains("decoded")),
            "{:?}",
            headers.checks()
        );
        let root = workspace("hcs-truncated");
        std::fs::copy(source.join("Index.idx.xml"), root.join("Index.idx.xml")).unwrap();
        let plane = "r03c07f01p01-ch1sk1fk1fl1.tiff";
        let bytes = std::fs::read(source.join(plane)).unwrap();
        std::fs::write(root.join(plane), &bytes[..bytes.len() - 1000]).unwrap();
        let report = check_depth(&root, Depth::HeadersOnly).unwrap().unwrap();
        assert!(!report.ok());
        let finding = report
            .findings()
            .iter()
            .find(|finding| finding.code == "plane_file_truncated")
            .expect("the truncated plane is located");
        assert!(finding.offset.is_some(), "{finding:?}");
        assert!(finding.offset.unwrap() > 0);
        let full = check_depth(&root, Depth::Full).unwrap().unwrap();
        assert!(!full.ok());
        let _ = std::fs::remove_dir_all(&root);
    }
}
