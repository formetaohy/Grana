use std::collections::BTreeMap;
use std::path::Path;

use crate::core::live;
use crate::core::model::{CheckReport, FileInfo, Finding, Severity};
use crate::core::reader::Dataset;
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
    } * first.samples_per_pixel.max(1) as usize;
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

fn finish_report(
    path: &Path,
    format: String,
    name: String,
    info: crate::core::Result<FileInfo>,
    depth: Depth,
    dataset: &mut dyn Dataset,
) -> Report {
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
    if let Some(acquisition) = live::assess_dataset(dataset, path) {
        live::apply_to_check(&mut check, &acquisition);
    }
    check.assurance = dataset.file_assurance();
    Report {
        format,
        name,
        summary,
        check,
    }
}

fn check_sequence_time_pages(path: &Path, depth: Depth) -> Result<Option<Report>, Error> {
    match crate::sequence::open_time_sequence(path) {
        Ok(Some((info, mut dataset))) => Ok(Some(finish_report(
            path,
            crate::sequence::FORMAT_ID.to_string(),
            "Numbered TIFF frame sequence".to_string(),
            Ok(info),
            depth,
            dataset.as_mut(),
        ))),
        Ok(None) => Ok(None),
        Err(error) => {
            let check = failed_format_report(
                path,
                crate::sequence::FORMAT_ID,
                &Error::open(Format::Readout, path, error.to_string()),
            );
            Ok(Some(Report {
                format: crate::sequence::FORMAT_ID.to_string(),
                name: "Numbered TIFF frame sequence".to_string(),
                summary: None,
                check,
            }))
        }
    }
}

fn check_core(path: &Path, depth: Depth, time_pages: bool) -> Result<Option<Report>, Error> {
    if time_pages && let Some(report) = check_sequence_time_pages(path, depth)? {
        return Ok(Some(report));
    }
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
    Ok(Some(finish_report(
        path,
        format,
        name,
        info,
        depth,
        dataset.as_mut(),
    )))
}

pub fn check(path: &Path) -> Result<Option<Report>, Error> {
    check_depth(path, Depth::Full, false)
}

pub fn check_depth(path: &Path, depth: Depth, time_pages: bool) -> Result<Option<Report>, Error> {
    if let Some(report) = check_core(path, depth, time_pages)? {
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
    } else if crate::nnunet::is_dataset(path) {
        (
            crate::nnunet::FORMAT_ID,
            "nnU-Net 3D dataset",
            crate::nnunet::check(path, depth),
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
