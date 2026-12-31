use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use grana_base::sync::Cancel;
use grana_core::{Calibration, Fingerprint};
use grana_display::CameraState;
use grana_figure::Figure;
use grana_localization::LocalizationReport;
use grana_scene::animation::{Animations, Timeline};
use grana_scene::{Dataset, Measure, MeasureState, Presentation, Scene, SceneShape, SceneState};
use grana_store::SpillStore;

use grana_base::codec::Encoder;

use crate::codec::{Decode, Encode, Reader};
use crate::error::Error;

const MAGIC: &[u8; 9] = b"granaproj";
const VERSION: u32 = 33;
const VERSION_BYTES: usize = size_of::<u32>();
const LENGTH: usize = size_of::<u64>();
const STEPS: usize = size_of::<u32>();
const HEADER: usize = MAGIC.len() + VERSION_BYTES + LENGTH + STEPS;
const COMPRESSION_LEVEL: i32 = 6;
const CHECKPOINT_COMPRESSION_LEVEL: i32 = 1;
const RAW_LIMIT: u64 = 16 << 30;
pub(crate) const GEOMETRY_LIMIT: u64 = u32::MAX as u64;
pub(crate) const TOPOLOGY_LIMIT: u64 = grana_object::TOPOLOGY_BYTES_LIMIT;
pub(crate) const SPOT_LIMIT: u64 = 512 << 20;
const STALE_AGE: Duration = Duration::from_secs(3600);
const HASH_OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
const HASH_PRIME: u64 = 0x0000_0100_0000_01b3;

fn mix(hash: u64, value: u64) -> u64 {
    (hash ^ value).wrapping_mul(HASH_PRIME)
}

pub const EXTENSION: &str = "grana";

pub const PACKAGE_EXTENSION: &str = "granashare";

pub fn is_project(path: &Path) -> bool {
    path.extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| extension.eq_ignore_ascii_case(EXTENSION))
}

pub(crate) fn is_package(path: &Path) -> bool {
    path.extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| extension.eq_ignore_ascii_case(PACKAGE_EXTENSION))
}

pub fn package_project(folder: &Path) -> Option<PathBuf> {
    if !folder.is_dir() {
        return None;
    }
    let mut found = None;
    for entry in std::fs::read_dir(folder).ok()?.flatten() {
        let candidate = entry.path();
        if !is_project(&candidate) {
            continue;
        }
        if found.is_some() {
            return None;
        }
        found = Some(candidate);
    }
    found
}

pub fn in_package(path: &Path) -> bool {
    path.ancestors().any(is_package)
}

#[derive(Debug, PartialEq)]
pub struct Project {
    pub shape: Shape,
    pub source: Source,
    pub fingerprint: Fingerprint,
    pub scene: SceneState,
    pub measure: MeasureState,
    pub view: ViewState,
    pub animations: Animations,
    pub views: Vec<NamedView>,
    pub panes: Vec<Pane>,
    pub figure: Figure,
    pub localizations: Vec<LocalizationRecord>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct LocalizationRecord {
    set: u64,
    layer: u32,
    report: LocalizationReport,
}

impl LocalizationRecord {
    pub fn new(set: u64, layer: u32, report: LocalizationReport) -> Self {
        Self { set, layer, report }
    }

    pub fn set(&self) -> u64 {
        self.set
    }

    pub fn layer(&self) -> u32 {
        self.layer
    }

    pub fn report(&self) -> &LocalizationReport {
        &self.report
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Pane {
    pub view: ViewState,
}

impl Pane {
    pub fn new(view: ViewState) -> Self {
        Self { view }
    }

    pub fn document(&self) -> u64 {
        self.view.document()
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct NamedView {
    pub name: String,
    pub view: ViewState,
    pub time: u32,
    pub presentation: Presentation,
}

impl NamedView {
    pub fn new(
        name: impl Into<String>,
        view: ViewState,
        time: u32,
        presentation: Presentation,
    ) -> Self {
        let name = name.into();
        assert!(
            !name.trim().is_empty(),
            "a named view carries a name of its own"
        );
        Self {
            name: name.trim().to_string(),
            view,
            time,
            presentation,
        }
    }

    pub fn document(&self) -> u64 {
        let mut hash = HASH_OFFSET;
        for byte in self.name.bytes() {
            hash = mix(hash, u64::from(byte));
        }
        hash = mix(hash, self.view.document());
        hash = mix(hash, u64::from(self.time));
        mix(hash, self.presentation.document())
    }
}

#[derive(Debug, PartialEq)]
pub struct Shape {
    pub extent: [u32; 3],
    pub spacing: [f32; 3],
    pub calibration: Calibration,
    pub frame_interval: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mismatch {
    Dataset,
    Shape,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Source {
    Synthetic {
        name: String,
    },
    File {
        name: String,
        path: PathBuf,
        series: usize,
        group: Option<String>,
        selection: Vec<String>,
        spacing: Option<[f32; 3]>,
        time_pages: bool,
    },
    Remote {
        name: String,
        url: String,
        series: usize,
        group: Option<String>,
        selection: Vec<String>,
        spacing: Option<[f32; 3]>,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub struct ViewState {
    pub camera: CameraState,
    pub timeline: Timeline,
    pub export: Export,
}

impl ViewState {
    pub fn document(&self) -> u64 {
        let mut hash = HASH_OFFSET;
        for value in self.camera.pivot {
            hash = mix(hash, u64::from(value.to_bits()));
        }
        for value in [
            self.camera.yaw,
            self.camera.pitch,
            self.camera.distance,
            self.camera.fov_y,
            self.camera.aperture,
            self.camera.focus,
        ] {
            hash = mix(hash, u64::from(value.to_bits()));
        }
        hash = mix(hash, self.camera.projection.index() as u64);
        match self.camera.slice {
            Some(slice) => {
                hash = mix(hash, 1);
                hash = mix(hash, slice.axis() as u64);
                for value in slice.right().to_array() {
                    hash = mix(hash, u64::from(value.to_bits()));
                }
                for value in slice.up().to_array() {
                    hash = mix(hash, u64::from(value.to_bits()));
                }
                hash = mix(hash, u64::from(slice.step().to_bits()));
            }
            None => hash = mix(hash, 0),
        }
        hash = mix(hash, self.timeline.document());
        mix(hash, self.export.document())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Export {
    pub image: u32,
    pub movie: u32,
    pub transparent: bool,
}

impl Export {
    pub const NATIVE: Self = Self {
        image: 0,
        movie: grana_display::OutputSize::DEFAULT_WIDTH,
        transparent: false,
    };

    pub const fn new(image: u32, movie: u32, transparent: bool) -> Self {
        Self {
            image,
            movie,
            transparent,
        }
    }

    pub fn matches(&self) -> bool {
        (self.image == 0
            || (grana_display::OutputSize::MIN..=grana_display::OutputSize::MAX)
                .contains(&self.image))
            && (self.movie == 0
                || (grana_display::OutputSize::MIN..=grana_display::OutputSize::MAX)
                    .contains(&self.movie))
    }

    pub fn document(&self) -> u64 {
        let mut hash = HASH_OFFSET;
        hash = mix(hash, u64::from(self.image));
        hash = mix(hash, u64::from(self.movie));
        mix(hash, u64::from(self.transparent))
    }
}

impl Project {
    pub fn capture(
        scene: &Scene,
        measure: &Measure,
        source: Source,
        view: ViewState,
        views: Vec<NamedView>,
        panes: Vec<Pane>,
        fingerprint: Fingerprint,
    ) -> Self {
        let panes = match panes.is_empty() {
            true => vec![Pane::new(view.clone())],
            false => panes,
        };
        let animations = Animations::new(view.timeline.clone());
        let extent = scene.dataset.extent();
        let spacing = scene.dataset.spacing();
        Self {
            shape: Shape {
                extent: [extent.x(), extent.y(), extent.z()],
                spacing: [spacing.x(), spacing.y(), spacing.z()],
                calibration: scene.dataset.pyramid().calibration(),
                frame_interval: scene.dataset.frame_interval(),
            },
            source,
            fingerprint,
            scene: scene.state(),
            measure: measure.state(scene),
            view,
            animations,
            views,
            panes,
            figure: Figure::default(),
            localizations: Vec::new(),
        }
    }

    #[must_use]
    pub fn with_animations(mut self, animations: Animations) -> Self {
        self.view.timeline = animations.current().clone();
        self.animations = animations;
        self
    }

    #[must_use]
    pub fn with_localizations(mut self, localizations: Vec<LocalizationRecord>) -> Self {
        self.localizations = localizations;
        self
    }

    #[must_use]
    pub fn with_figure(mut self, figure: Figure) -> Self {
        assert!(figure.valid(), "a project stores a valid figure");
        self.figure = figure;
        self
    }

    pub fn matches(&self, dataset: &Dataset, fingerprint: Fingerprint) -> Result<(), Mismatch> {
        if self.fingerprint != fingerprint {
            return Err(Mismatch::Dataset);
        }
        let extent = dataset.extent();
        let shape = self.shape.extent == [extent.x(), extent.y(), extent.z()];
        let scene = self
            .scene
            .validate(SceneShape::new(dataset.channels(), dataset.frame_count()))
            .is_ok();
        if !shape || !scene {
            return Err(Mismatch::Shape);
        }
        Ok(())
    }

    pub fn write(
        &self,
        path: &Path,
        cancel: &Cancel,
        progress: &mut dyn FnMut(usize, usize),
    ) -> Result<(), Error> {
        self.write_with(path, cancel, progress, COMPRESSION_LEVEL)
    }

    pub fn write_checkpoint(
        &self,
        path: &Path,
        cancel: &Cancel,
        progress: &mut dyn FnMut(usize, usize),
    ) -> Result<(), Error> {
        self.write_with(path, cancel, progress, CHECKPOINT_COMPRESSION_LEVEL)
    }

    fn write_with(
        &self,
        path: &Path,
        cancel: &Cancel,
        progress: &mut dyn FnMut(usize, usize),
        level: i32,
    ) -> Result<(), Error> {
        let atomic = grana_file::Atomic::file(path).map_err(|error| Error::Write {
            path: path.to_path_buf(),
            detail: error.to_string(),
        })?;
        let total = self.steps();
        self.write_stream(atomic.staging(), path, total, cancel, progress, level)?;
        atomic.commit().map_err(|error| Error::Write {
            path: path.to_path_buf(),
            detail: error.to_string(),
        })
    }

    pub fn read(
        path: &Path,
        store: Arc<SpillStore>,
        cancel: &Cancel,
        progress: &mut dyn FnMut(usize, usize),
    ) -> Result<Self, Error> {
        let format = |detail: &str| {
            if cancel.cancelled() {
                return Error::Cancelled;
            }
            Error::Format {
                path: path.to_path_buf(),
                detail: detail.to_string(),
            }
        };
        let read = |detail: String| {
            if cancel.cancelled() {
                return Error::Cancelled;
            }
            Error::Read {
                path: path.to_path_buf(),
                detail,
            }
        };
        let mut file = std::fs::File::open(path).map_err(|error| read(error.to_string()))?;
        let mut header = [0u8; HEADER];
        file.read_exact(&mut header)
            .map_err(|_| format("the file does not carry a grana project header"))?;
        if &header[..MAGIC.len()] != MAGIC {
            return Err(format("the file does not carry a grana project header"));
        }
        let mut version = [0u8; VERSION_BYTES];
        version.copy_from_slice(&header[MAGIC.len()..MAGIC.len() + VERSION_BYTES]);
        let version = u32::from_le_bytes(version);
        if version != VERSION {
            return Err(format(&format!(
                "the project was written by schema {version}, and this build reads schema {VERSION}"
            )));
        }
        let start = MAGIC.len() + VERSION_BYTES;
        let mut length = [0u8; LENGTH];
        length.copy_from_slice(&header[start..start + LENGTH]);
        let mut steps = [0u8; STEPS];
        steps.copy_from_slice(&header[start + LENGTH..HEADER]);
        let total = u32::from_le_bytes(steps) as usize;
        let raw_length = u64::from_le_bytes(length);
        if raw_length > RAW_LIMIT {
            return Err(format("the project declares an impossible payload size"));
        }
        let raw_length = usize::try_from(raw_length)
            .map_err(|_| format("the project declares an impossible payload size"))?;
        let mut decoder = zstd::Decoder::new(file)
            .map_err(|error| format(&format!("the payload does not decompress: {error}")))?;
        let mut report = |done: usize| progress(done, total);
        let mut reader = Reader::new(&mut decoder, raw_length, store, cancel, &mut report);
        let project = Project::decode(&mut reader).map_err(format)?;
        reader.done().map_err(format)?;
        Ok(project)
    }

    fn steps(&self) -> usize {
        self.scene
            .sets()
            .iter()
            .flat_map(|set| set.frames().iter().flatten())
            .map(grana_scene::Frame::write_steps)
            .sum()
    }

    fn write_stream(
        &self,
        temporary: &Path,
        path: &Path,
        total: usize,
        cancel: &Cancel,
        progress: &mut dyn FnMut(usize, usize),
        level: i32,
    ) -> Result<(), Error> {
        let write = |detail: String| {
            if cancel.cancelled() {
                return Error::Cancelled;
            }
            Error::Write {
                path: path.to_path_buf(),
                detail,
            }
        };
        sweep(path);
        let mut file =
            std::fs::File::create(temporary).map_err(|error| write(error.to_string()))?;
        file.write_all(MAGIC)
            .map_err(|error| write(error.to_string()))?;
        file.write_all(&VERSION.to_le_bytes())
            .map_err(|error| write(error.to_string()))?;
        file.write_all(&[0u8; LENGTH + STEPS])
            .map_err(|error| write(error.to_string()))?;
        let mut encoder =
            zstd::Encoder::new(file, level).map_err(|error| write(error.to_string()))?;
        encoder
            .include_checksum(true)
            .map_err(|error| write(error.to_string()))?;
        let raw = {
            let mut report = |done: usize| progress(done, total);
            let mut writer = Encoder::stream(&mut encoder, cancel, &mut report);
            self.encode(&mut writer);
            if let Some(error) = writer.fault() {
                return Err(write(error.to_string()));
            }
            debug_assert_eq!(
                writer.steps(),
                total,
                "a project announces its written steps"
            );
            writer.len()
        };
        if raw as u64 > RAW_LIMIT {
            return Err(write(format!(
                "the project payload holds {raw} bytes, and this build reads at most {RAW_LIMIT}"
            )));
        }
        let mut file = encoder.finish().map_err(|error| write(error.to_string()))?;
        file.seek(SeekFrom::Start((MAGIC.len() + VERSION_BYTES) as u64))
            .map_err(|error| write(error.to_string()))?;
        file.write_all(&(raw as u64).to_le_bytes())
            .map_err(|error| write(error.to_string()))?;
        let steps = u32::try_from(total).map_err(|_| write("too many steps".to_string()))?;
        file.write_all(&steps.to_le_bytes())
            .map_err(|error| write(error.to_string()))?;
        file.flush().map_err(|error| write(error.to_string()))?;
        file.sync_all().map_err(|error| write(error.to_string()))?;
        Ok(())
    }
}

fn sweep(path: &Path) {
    let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
        return;
    };
    let Some(directory) = path.parent() else {
        return;
    };
    let Ok(entries) = std::fs::read_dir(directory) else {
        return;
    };
    let prefix = format!(".{name}.");
    for entry in entries.flatten() {
        let candidate = entry.path();
        let Some(candidate_name) = candidate.file_name().and_then(|name| name.to_str()) else {
            continue;
        };
        if !candidate_name.starts_with(&prefix) || !candidate_name.ends_with(".part") {
            continue;
        }
        let stale = entry
            .metadata()
            .ok()
            .and_then(|metadata| grana_file::age(&metadata))
            .is_none_or(|age| age >= STALE_AGE);
        if stale {
            let _ = std::fs::remove_file(&candidate);
        }
    }
}
