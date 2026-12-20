//! `--strict`: a dataset wrapper that refuses outputs its file's assurance does not validate.
//!
//! [`crate::core::Registry::strict`] wraps every dataset it opens in a [`StrictDataset`]. The wrapper
//! assesses the file once ([`crate::core::assurance::assess_dataset`]) and then answers each request by
//! scope: image planes need `pixels`, spectra and scan headers `spectra`, sweeps `traces`, table
//! rows `tables`, and `info`, the vendor tree and per-frame records `metadata`. A refused scope
//! fails with exit 6 (`unsupported_feature`) and a hint. Integrity checks (`check`), the structural
//! listing (`info --view structure`), provenance and attachments are never refused: they report on
//! the file rather than returning its measured values.

use std::path::PathBuf;

use crate::core::assurance::{Assurance, Observations, Scope};
use crate::core::error::{Error, Result};
use crate::core::model::{AttachmentInfo, CheckReport, FileInfo, LsEntry, Spectrum, Table, Trace};
use crate::core::pixel::Plane;
use crate::core::provenance::ProvenanceMap;
use crate::core::reader::{Dataset, PlaneIndex, SpectrumView};

/// A dataset that refuses unvalidated outputs (see the module docs).
pub struct StrictDataset {
    inner: Box<dyn Dataset>,
    format_id: String,
    /// `None` when `info` itself failed: then every measured output is refused with that error.
    assurance: Option<Assurance>,
    info_error: Option<String>,
}

impl std::fmt::Debug for StrictDataset {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StrictDataset")
            .field("format_id", &self.format_id)
            .field("assurance", &self.assurance.as_ref().map(|a| a.level))
            .finish_non_exhaustive()
    }
}

impl StrictDataset {
    /// Assess `inner` and wrap it.
    pub fn wrap(inner: Box<dyn Dataset>) -> Result<Box<dyn Dataset>> {
        let (format_id, assurance, info_error) = match inner.info() {
            Ok(info) => {
                let a = crate::core::assurance::assess_dataset(inner.as_ref(), &info);
                (info.format.id.clone(), Some(a), None)
            }
            Err(e) => (String::from("unknown"), None, Some(e.to_string())),
        };
        Ok(Box::new(StrictDataset {
            inner,
            format_id,
            assurance,
            info_error,
        }))
    }

    /// The file's assurance, when `info` could be read.
    pub fn assurance(&self) -> Option<&Assurance> {
        self.assurance.as_ref()
    }

    fn gate(&self, scope: Scope) -> Result<()> {
        match (&self.assurance, &self.info_error) {
            (Some(a), _) => match a.strict_error(&self.format_id, scope) {
                Some(e) => Err(e),
                None => Ok(()),
            },
            (None, Some(msg)) => Err(Error::Unsupported {
                format: "strict",
                feature: format!(
                    "returning {} from a file whose header could not be read ({msg})",
                    scope.as_str()
                ),
                hint: Some(
                    "--strict needs the file's header to assess it; run `grana validate FILE` to see what is wrong."
                        .into(),
                ),
            }),
            (None, None) => Ok(()),
        }
    }
}

impl Dataset for StrictDataset {
    fn info(&self) -> Result<FileInfo> {
        self.gate(Scope::Metadata)?;
        self.inner.info()
    }
    fn vendor_metadata(&self) -> Result<serde_json::Value> {
        self.gate(Scope::Metadata)?;
        self.inner.vendor_metadata()
    }
    fn provenance(&self) -> ProvenanceMap {
        self.inner.provenance()
    }
    fn entries(&self) -> Result<Vec<LsEntry>> {
        self.inner.entries()
    }
    fn read_plane(&mut self, image: u32, index: PlaneIndex) -> Result<Plane> {
        self.gate(Scope::Pixels)?;
        self.inner.read_plane(image, index)
    }
    fn sum_planes(&mut self, image: u32, c: u32, z: u32, ts: &[u32]) -> Result<Plane> {
        self.gate(Scope::Pixels)?;
        self.inner.sum_planes(image, c, z, ts)
    }
    fn check(&mut self) -> Result<CheckReport> {
        self.inner.check()
    }
    fn check_headers(&mut self) -> Result<CheckReport> {
        self.inner.check_headers()
    }
    fn member_files(&self) -> Vec<PathBuf> {
        self.inner.member_files()
    }
    fn write_state(&self) -> Option<crate::core::live::WriteState> {
        self.inner.write_state()
    }
    fn read_table(&mut self, index: u32, first_row: u64, max_rows: u64) -> Result<Table> {
        self.gate(Scope::Tables)?;
        self.inner.read_table(index, first_row, max_rows)
    }
    fn read_trace(
        &mut self,
        index: u32,
        sweep: u32,
        first_sample: u64,
        max_samples: u64,
    ) -> Result<Trace> {
        self.gate(Scope::Traces)?;
        self.inner
            .read_trace(index, sweep, first_sample, max_samples)
    }
    fn read_spectrum(&mut self, index: u32, spectrum: u64) -> Result<Spectrum> {
        self.gate(Scope::Spectra)?;
        self.inner.read_spectrum(index, spectrum)
    }
    fn spectrum_ms_levels(&mut self, run: u32) -> Result<Option<Vec<u32>>> {
        self.gate(Scope::Spectra)?;
        self.inner.spectrum_ms_levels(run)
    }
    fn find_spectrum(&mut self, run: u32, scan_number: u64) -> Result<Option<u64>> {
        self.gate(Scope::Spectra)?;
        self.inner.find_spectrum(run, scan_number)
    }
    fn visit_scan_headers(
        &mut self,
        run: u32,
        first: u64,
        visit: &mut dyn FnMut(crate::core::scans::ScanHeader) -> bool,
    ) -> Result<bool> {
        self.gate(Scope::Spectra)?;
        self.inner.visit_scan_headers(run, first, visit)
    }
    fn read_spectrum_view(
        &mut self,
        index: u32,
        spectrum: u64,
        view: SpectrumView,
    ) -> Result<Spectrum> {
        self.gate(Scope::Spectra)?;
        self.inner.read_spectrum_view(index, spectrum, view)
    }
    fn read_plane_level(&mut self, image: u32, index: PlaneIndex, level: u32) -> Result<Plane> {
        self.gate(Scope::Pixels)?;
        self.inner.read_plane_level(image, index, level)
    }
    fn read_region(
        &mut self,
        image: u32,
        index: PlaneIndex,
        level: u32,
        region: crate::core::region::Region,
    ) -> Result<Plane> {
        self.gate(Scope::Pixels)?;
        self.inner.read_region(image, index, level, region)
    }
    fn stored_areas(
        &mut self,
        image: u32,
        index: PlaneIndex,
        level: u32,
        region: Option<crate::core::region::Region>,
    ) -> Result<Option<Vec<crate::core::region::Region>>> {
        self.gate(Scope::Pixels)?;
        self.inner.stored_areas(image, index, level, region)
    }
    fn reads_strips(&self, image: u32, level: u32) -> bool {
        self.inner.reads_strips(image, level)
    }
    fn read_strips(
        &mut self,
        image: u32,
        index: PlaneIndex,
        level: u32,
        strips: &[crate::core::region::Region],
        sink: &mut dyn FnMut(Plane) -> Result<()>,
    ) -> Result<()> {
        self.gate(Scope::Pixels)?;
        self.inner.read_strips(image, index, level, strips, sink)
    }
    fn pixels_refused(&self, image: u32) -> Option<String> {
        self.inner.pixels_refused(image)
    }
    fn z_planes_per_chunk(&self, image: u32, level: u32) -> u32 {
        self.inner.z_planes_per_chunk(image, level)
    }
    fn attachments(&self) -> Result<Vec<AttachmentInfo>> {
        self.inner.attachments()
    }
    fn read_attachment(&mut self, index: u32) -> Result<Vec<u8>> {
        self.inner.read_attachment(index)
    }
    fn frames(&self, image: u32, limit: Option<usize>) -> Result<(u64, Vec<serde_json::Value>)> {
        self.gate(Scope::Metadata)?;
        self.inner.frames(image, limit)
    }
    fn experiment(&self) -> Option<crate::core::experiment::Experiment> {
        self.inner.experiment()
    }
    fn plate(&self) -> Option<crate::core::plate::PlateSummary> {
        self.inner.plate()
    }
    fn assurance_observations(&self) -> Observations {
        self.inner.assurance_observations()
    }
    fn file_assurance(&self) -> Option<Assurance> {
        self.assurance.clone()
    }
    fn is_strict(&self) -> bool {
        true
    }
    fn exclude_flagged_peaks(&mut self, exclude: bool) -> bool {
        self.inner.exclude_flagged_peaks(exclude)
    }
    fn set_lock_mass(&mut self, reference_mz: Option<f64>) -> crate::core::Result<bool> {
        self.inner.set_lock_mass(reference_mz)
    }
}
