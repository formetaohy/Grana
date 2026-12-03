use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use grana_animation::Timeline;
use grana_display::CameraState;
use grana_scene::{Dataset, Measure, MeasureState, Scene, SceneShape, SceneState};
use grana_store::SpillStore;
use grana_volume::{Calibration, Fingerprint};

use grana_codec::Encoder;

use crate::codec::{Decode, Encode, Reader};
use crate::error::Error;

const MAGIC: &[u8; 9] = b"granaproj";
const VERSION: u32 = 105;
const VERSION_BYTES: usize = size_of::<u32>();
const LENGTH: usize = size_of::<u64>();
const STEPS: usize = size_of::<u32>();
const HEADER: usize = MAGIC.len() + VERSION_BYTES + LENGTH + STEPS;
const COMPRESSION_LEVEL: i32 = 6;
const RAW_LIMIT: u64 = 16 << 30;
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

pub fn is_package(path: &Path) -> bool {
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
    pub views: Vec<NamedView>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct NamedView {
    pub name: String,
    pub view: ViewState,
}

impl NamedView {
    pub fn new(name: impl Into<String>, view: ViewState) -> Self {
        let name = name.into();
        assert!(
            !name.trim().is_empty(),
            "a named view carries a name of its own"
        );
        Self {
            name: name.trim().to_string(),
            view,
        }
    }

    pub fn document(&self) -> u64 {
        let mut hash = HASH_OFFSET;
        for byte in self.name.bytes() {
            hash = mix(hash, u64::from(byte));
        }
        mix(hash, self.view.document())
    }
}

#[derive(Debug, PartialEq)]
pub struct Shape {
    pub extent: [u32; 3],
    pub spacing: [f32; 3],
    pub calibration: Calibration,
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
    },
    Remote {
        name: String,
        url: String,
        series: usize,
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
            && (grana_display::OutputSize::MIN..=grana_display::OutputSize::MAX)
                .contains(&self.movie)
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
        fingerprint: Fingerprint,
    ) -> Self {
        let extent = scene.dataset.extent();
        let spacing = scene.dataset.spacing();
        Self {
            shape: Shape {
                extent: [extent.x(), extent.y(), extent.z()],
                spacing: [spacing.x(), spacing.y(), spacing.z()],
                calibration: scene.dataset.pyramid().calibration(),
            },
            source,
            fingerprint,
            scene: scene.state(),
            measure: measure.state(scene),
            view,
            views,
        }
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
        cancel: &AtomicBool,
        progress: &mut dyn FnMut(usize, usize),
    ) -> Result<(), Error> {
        let atomic = grana_file::Atomic::file(path).map_err(|error| Error::Write {
            path: path.to_path_buf(),
            detail: error.to_string(),
        })?;
        let total = self.steps();
        self.write_stream(atomic.staging(), path, total, cancel, progress)?;
        atomic.commit().map_err(|error| Error::Write {
            path: path.to_path_buf(),
            detail: error.to_string(),
        })
    }

    pub fn read(
        path: &Path,
        store: Arc<SpillStore>,
        cancel: &AtomicBool,
        progress: &mut dyn FnMut(usize, usize),
    ) -> Result<Self, Error> {
        let format = |detail: &str| {
            if cancel.load(Ordering::Relaxed) {
                return Error::Cancelled;
            }
            Error::Format {
                path: path.to_path_buf(),
                detail: detail.to_string(),
            }
        };
        let read = |detail: String| {
            if cancel.load(Ordering::Relaxed) {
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
            .sets
            .iter()
            .flat_map(|set| set.frames.iter().flatten())
            .map(grana_scene::Frame::write_steps)
            .sum()
    }

    fn write_stream(
        &self,
        temporary: &Path,
        path: &Path,
        total: usize,
        cancel: &AtomicBool,
        progress: &mut dyn FnMut(usize, usize),
    ) -> Result<(), Error> {
        let write = |detail: String| {
            if cancel.load(Ordering::Relaxed) {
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
        let mut encoder = zstd::Encoder::new(file, COMPRESSION_LEVEL)
            .map_err(|error| write(error.to_string()))?;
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
            .and_then(|metadata| metadata.modified())
            .ok()
            .and_then(|modified| modified.elapsed().ok())
            .is_none_or(|age| age >= STALE_AGE);
        if stale {
            let _ = std::fs::remove_file(&candidate);
        }
    }
}

#[cfg(test)]
mod probe {
    use std::sync::Arc;
    use std::sync::atomic::AtomicBool;
    use std::time::Instant;

    use grana_animation::Timeline;
    use grana_display::{
        CameraProjection, CameraState, Palette, Shading, TransferFunction, VolumeStyle,
    };
    use grana_measure::{ColocSettings, MeasureView};
    use grana_object::{IntensityTable, ObjectId, ObjectIds, SampleStatistics, Spot, SpotSet};
    use grana_scene::{
        Alignment, AnnotationState, ChannelState, ColocState, ColorState, Drifts, Frame,
        LocalizationSource, ObjectFrame, ObjectKind, ObjectParams, Provenance, Registration,
        Revision, SceneState, Seeds, SetState, Visibility,
    };
    use grana_volume::{
        Calibration, CalibrationOrigin, Clip, Fingerprint, Intensity, Reach, Region, Spacing,
    };

    use crate::project::{Export, Project, Shape, Source, ViewState};

    const FRAMES: usize = 1;
    const SPOTS: usize = 1 << 20;
    const CHANNELS: usize = 4;

    fn frame(seed: u32) -> Frame {
        let mut state = seed as u64 * 2_654_435_761 + 1;
        let mut random = move || {
            state = state.wrapping_mul(6364136223846793005).wrapping_add(1);
            (state >> 33) as f32 / u32::MAX as f32
        };
        let ids = ObjectIds::new((1..=SPOTS as u32).map(ObjectId::new).collect::<Vec<_>>());
        let spots = (0..SPOTS)
            .map(|index| {
                let center = [
                    (index % 1024) as f32 + random() * 0.5,
                    (index / 1024 % 1024) as f32 + random() * 0.5,
                    (index / 1024 / 1024) as f32 * 4.0 + random(),
                ];
                Spot::new(center, 0.6 + random() * 0.3, 0.4 + random() * 0.4)
            })
            .collect::<Vec<_>>();
        let statistics = SampleStatistics::new(120.0, 40.0, 400.0, 30.0, 600.0);
        let intensities = IntensityTable::new(CHANNELS, vec![Some(statistics); SPOTS * CHANNELS]);
        let set = SpotSet::new(0, ids, spots, intensities);
        Frame::resident(Arc::new(ObjectFrame::Spots(Arc::new(set))))
    }

    fn coloring<M>() -> ColorState<M> {
        ColorState {
            metric: None,
            palette: Palette::Viridis,
            reversed: false,
            manual: None,
        }
    }

    fn scene() -> SceneState {
        let frames = (0..FRAMES).map(|index| Some(frame(index as u32))).collect();
        let spacing = Spacing::new(0.1, 0.1, 0.3);
        let track_style = ObjectKind::Spots.track_style(spacing);
        let removed = vec![Vec::new(); FRAMES];
        let curation =
            grana_scene::Curation::restored(FRAMES, &removed, &[], &[]).expect("an empty curation");
        let set = SetState {
            id: 1,
            key: grana_scene::ObjectSetKey::parse("spots").expect("a key"),
            kind: ObjectKind::Spots,
            name: "spots".to_string(),
            channel: 0,
            color: [0.2, 0.6, 1.0],
            visible: true,
            labels: false,
            label: None,
            hidden: Arc::new(Vec::new()),
            opacity: 1.0,
            material: Default::default(),
            params: ObjectParams::Spots(grana_object::SpotParams::new(
                Reach::of([0.4, 0.4, 0.4]),
                0.1,
            )),
            track_style,
            tracks: None,
            object_color: coloring(),
            track_color: coloring(),
            classifier: None,
            grouping: Default::default(),
            object_coloc: None,
            label_export: None,
            localization: None::<LocalizationSource>,
            alignment: Alignment::identity(0),
            seeds: Seeds::points(FRAMES),
            frames,
            relations: Vec::new(),
            visibility: Visibility::All,
            provenance: Provenance::Detection,
            version: 0,
            curation: Arc::new(curation),
            document: Revision::mint(),
        };
        SceneState {
            channels: (0..CHANNELS)
                .map(|_| ChannelState {
                    enabled: true,
                    opacity: 1.0,
                    window: Intensity::new(0.0, 1.0),
                    tint: [0.25, 0.55, 1.0],
                    transfer: Some(TransferFunction::grayscale()),
                    volume: VolumeStyle::default(),
                })
                .collect(),
            derived: Vec::new(),
            selected: 0,
            shading: Shading::default(),
            step_scale: 1.0,
            exposure: 1.0,
            region: Region::none(),
            clip: Clip::default(),
            drifts: Drifts::new(),
            registration: Registration::default(),
            mask: None,
            mask_filter: None,
            mask_radius: 0.0,
            annotations: AnnotationState {
                entries: Vec::new(),
                selected: None,
                counts: [0; 2],
            },
            time: 0,
            selections: Vec::new(),
            sets: vec![set],
            coloc: ColocState {
                pair: None,
                results: Vec::new(),
                settings: ColocSettings::new(1, 1),
                revision: Revision::mint(),
            },
            calibration: CalibrationOrigin::default(),
        }
    }

    fn project() -> Project {
        Project {
            shape: Shape {
                extent: [1024, 1024, 16],
                spacing: [0.1, 0.1, 0.3],
                calibration: Calibration::Uncalibrated,
            },
            source: Source::Synthetic {
                name: "probe".to_string(),
            },
            fingerprint: Fingerprint::new([7; 32]),
            scene: scene(),
            measure: grana_scene::MeasureState {
                set: None,
                target: None,
                group: grana_measure::Group::Object,
                aggregate: grana_measure::Aggregate::MEAN,
                scope: grana_measure::Scope::All,
                filters: Vec::new(),
                lasso: None,
                sort: None,
                columns: Vec::new(),
                visibility: true,
                view: MeasureView::Table,
                axes: None,
            },
            view: ViewState {
                camera: CameraState {
                    pivot: [0.0; 3],
                    yaw: 0.0,
                    pitch: 0.0,
                    distance: 100.0,
                    fov_y: 45f32.to_radians(),
                    projection: CameraProjection::Perspective,
                    aperture: 0.0,
                    focus: 100.0,
                    slice: None,
                },
                timeline: Timeline::default(),
                export: Export::NATIVE,
            },
            views: Vec::new(),
        }
    }

    #[test]
    fn localization_open_roundtrips_paged_bytes() {
        let directory = std::env::temp_dir().join("grana-probe-passthrough");
        std::fs::create_dir_all(&directory).expect("the probe directory creates");
        let path = directory.join("probe.grana");
        let cancel = AtomicBool::new(false);
        let project = project();
        let original = project.scene.sets[0].frames[0].clone();
        let started = Instant::now();
        project
            .write(&path, &cancel, &mut |_, _| {})
            .expect("the probe project writes");
        let wrote = started.elapsed();
        drop(project);
        let file = std::fs::metadata(&path)
            .expect("the probe file exists")
            .len();
        let started = Instant::now();
        let loaded = Project::read(
            &path,
            grana_store::SpillStore::memory(),
            &cancel,
            &mut |_, _| {},
        )
        .expect("the probe project reads");
        let read = started.elapsed();
        let set = loaded.scene.sets.first().expect("the probe set exists");
        let frame = set.frames[0].as_ref().expect("the probe frame exists");
        eprintln!(
            "probe: write {wrote:?} read {read:?} file {:.1}MiB objects {}",
            file as f64 / (1 << 20) as f64,
            frame.objects(),
        );
        assert!(
            matches!(frame, Frame::Paged { .. }),
            "a localization frame stays paged after reading"
        );
        assert_eq!(frame.objects(), SPOTS, "the probe frame keeps its spots");
        assert_eq!(
            frame.ids(),
            original.as_ref().expect("the original frame exists").ids(),
            "the probe frame keeps its object ids without decoding"
        );
        assert_eq!(
            frame,
            original.as_ref().expect("the original frame exists"),
            "the roundtrip frame carries the identical payload"
        );
        assert!(
            read.as_secs_f64() < 1.0,
            "reading a million-spot localization frame decodes lazily: {read:?}"
        );
        let _ = std::fs::remove_file(&path);
    }
}
