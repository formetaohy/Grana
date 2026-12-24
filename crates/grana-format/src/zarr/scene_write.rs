use std::collections::HashSet;
use std::path::{Path, PathBuf};

use crate::archive::ImageSpec;
use serde_json::{Value, json};

use crate::zarr::Error;
use crate::zarr::hcs;
use crate::zarr::journal::Journal;
use crate::zarr::naming;
use crate::zarr::ozx;
use crate::zarr::schema;
use crate::zarr::write::{self, Resume};

const SCENE_SYSTEM: &str = "scene";

const AXIS_PERMUTATION: [[f64; 3]; 3] = [[0.0, 0.0, 1.0], [0.0, 1.0, 0.0], [1.0, 0.0, 0.0]];

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ScenePlacement {
    linear: [[f64; 3]; 3],
    offset: [f64; 3],
}

impl ScenePlacement {
    pub fn new(linear: [[f64; 3]; 3], offset: [f64; 3]) -> Self {
        assert!(
            linear
                .iter()
                .flatten()
                .chain(offset.iter())
                .all(|value| value.is_finite()),
            "a scene placement carries finite coefficients"
        );
        Self { linear, offset }
    }

    pub fn physical(linear: [[f64; 3]; 3], offset: [f64; 3]) -> Self {
        let mut placed = [[0.0; 3]; 3];
        for row in 0..3 {
            for column in 0..3 {
                placed[row][column] = (0..3)
                    .map(|axis| linear[row][axis] * AXIS_PERMUTATION[axis][column])
                    .sum();
            }
        }
        Self::new(placed, offset)
    }

    pub fn linear(&self) -> [[f64; 3]; 3] {
        self.linear
    }

    pub fn offset(&self) -> [f64; 3] {
        self.offset
    }
}

pub struct SceneWriter {
    root: PathBuf,
    staging: PathBuf,
    atomic: Option<grana_file::Atomic>,
    cleanup: Option<PathBuf>,
    archive: bool,
    members: HashSet<String>,
    transforms: Vec<Value>,
    axes: Option<Vec<Value>>,
    sidecar: Option<(String, String)>,
    journal: Option<Journal>,
    memory: Option<u64>,
}

impl Drop for SceneWriter {
    fn drop(&mut self) {
        if let Some(path) = self.cleanup.take() {
            let _ = std::fs::remove_dir_all(path);
        }
    }
}

impl SceneWriter {
    pub fn create(path: &Path) -> Result<Self, Error> {
        Self::open(path, None, None)
    }

    pub fn create_budgeted(path: &Path, memory: Option<u64>) -> Result<Self, Error> {
        Self::open(path, None, memory)
    }

    pub fn resumable(path: &Path, resume: Resume<'_>, memory: Option<u64>) -> Result<Self, Error> {
        Self::open(path, Some(resume), memory)
    }

    fn open(path: &Path, resume: Option<Resume<'_>>, memory: Option<u64>) -> Result<Self, Error> {
        let archive = ozx::is_archive(path);
        if archive && path.is_dir() {
            return Err(fault(path, "the destination is a folder".to_string()));
        }
        if !archive && path.is_file() {
            return Err(fault(path, "the destination is a file".to_string()));
        }
        let mut journal = None;
        let (staging, atomic, cleanup) = match resume {
            Some(resume) => {
                let opened = Journal::open(path, resume.fingerprint(), resume.enabled())?;
                let staging = opened.staging().to_path_buf();
                let atomic = if archive {
                    None
                } else {
                    Some(
                        grana_file::Atomic::adopt_directory(path, &staging)
                            .map_err(|error| fault(path, error.to_string()))?,
                    )
                };
                journal = Some(opened);
                (staging, atomic, None)
            }
            None => {
                if archive {
                    let staging = ozx::staging_path(path).map_err(|detail| fault(path, detail))?;
                    (staging.clone(), None, Some(staging))
                } else {
                    let atomic = grana_file::Atomic::directory(path)
                        .map_err(|error| fault(path, error.to_string()))?;
                    let staging = atomic.staging().to_path_buf();
                    (staging, Some(atomic), None)
                }
            }
        };
        Ok(Self {
            root: path.to_path_buf(),
            staging,
            atomic,
            cleanup,
            archive,
            members: HashSet::new(),
            transforms: Vec::new(),
            axes: None,
            sidecar: None,
            journal,
            memory,
        })
    }

    pub fn resumed(&self) -> u64 {
        self.journal.as_ref().map_or(0, Journal::resumed)
    }

    pub fn set_memory(&mut self, memory: Option<u64>) {
        self.memory = memory;
    }

    pub fn sidecar(&mut self, name: &str, text: &str) {
        assert!(
            !name.is_empty() && name != "." && name != ".." && !name.contains(['/', '\\']),
            "a scene sidecar is a plain file name"
        );
        self.sidecar = Some((name.to_string(), text.to_string()));
    }

    pub fn image(&mut self, group: &str, spec: &mut ImageSpec<'_>) -> Result<(), Error> {
        self.add(group, spec, None)
    }

    pub fn placed_image(
        &mut self,
        group: &str,
        spec: &mut ImageSpec<'_>,
        placement: ScenePlacement,
    ) -> Result<(), Error> {
        self.add(group, spec, Some(placement))
    }

    fn add(
        &mut self,
        group: &str,
        spec: &mut ImageSpec<'_>,
        placement: Option<ScenePlacement>,
    ) -> Result<(), Error> {
        spec.check();
        if !naming::valid(group) {
            return Err(fault(
                &self.root,
                format!("the scene member name `{group}` is not valid"),
            ));
        }
        if !self.members.insert(group.to_string()) {
            return Err(fault(
                &self.root,
                format!("the scene member `{group}` is used twice"),
            ));
        }
        if self.axes.is_none() {
            let measured = spec.calibration.measured();
            let matrix = placement.map_or_else(
                || schema::placement(spec.levels[0], 3),
                |placement| placement.linear,
            );
            let orientations = schema::oriented(spec.orientations, matrix, 3);
            self.axes = Some(schema::display_axes(3, measured, orientations));
        }
        self.transforms
            .push(member_transform(group, spec, placement));
        write::build_group(
            &self.staging,
            &hcs::join("/", group),
            spec,
            self.journal.as_ref(),
            self.memory,
        )
        .map_err(|detail| fault(&self.root, detail))?;
        if spec.cancelled() {
            return Err(fault(&self.root, write::CANCELLED.to_string()));
        }
        Ok(())
    }

    pub fn commit(mut self) -> Result<u64, Error> {
        if self.members.is_empty() {
            return Err(fault(
                &self.root,
                "a scene holds at least one member image".to_string(),
            ));
        }
        if let Some((name, text)) = &self.sidecar {
            std::fs::write(self.staging.join(name), text)
                .map_err(|error| fault(&self.root, error.to_string()))?;
        }
        let axes = self
            .axes
            .take()
            .expect("a scene with members declares its axes");
        let attributes = json!({
            "ome": {
                "version": schema::Schema::Named.version(),
                "scene": {
                    "coordinateSystems": [{
                        "name": SCENE_SYSTEM,
                        "axes": axes,
                    }],
                    "coordinateTransformations": self.transforms,
                },
            },
        });
        let document = json!({
            "zarr_format": 3,
            "node_type": "group",
            "attributes": attributes,
        });
        let bytes =
            serde_json::to_vec(&document).map_err(|error| fault(&self.root, error.to_string()))?;
        std::fs::write(self.staging.join("zarr.json"), bytes)
            .map_err(|error| fault(&self.root, error.to_string()))?;
        crate::zarr::consolidate::refresh(&self.staging)
            .map_err(|detail| fault(&self.root, detail))?;
        if self.archive {
            let bytes =
                ozx::pack(&self.staging, &self.root).map_err(|detail| fault(&self.root, detail))?;
            if let Some(path) = self.cleanup.take() {
                let _ = std::fs::remove_dir_all(path);
            }
            if let Some(journal) = self.journal.take() {
                journal
                    .complete()
                    .map_err(|error| fault(&self.root, error.to_string()))?;
            }
            return Ok(bytes);
        }
        let bytes = grana_file::bytes(&self.staging)
            .map_err(|error| fault(&self.root, format!("failed to measure the store: {error}")))?;
        let atomic = self.atomic.take().expect("the directory store is open");
        atomic.commit().map_err(|error| {
            fault(
                &self.root,
                format!("failed to move the store into place: {error}"),
            )
        })?;
        if let Some(journal) = self.journal.take() {
            journal
                .complete()
                .map_err(|error| fault(&self.root, error.to_string()))?;
        }
        Ok(bytes)
    }
}

fn member_transform(group: &str, spec: &ImageSpec<'_>, placement: Option<ScenePlacement>) -> Value {
    let (matrix, offset) = match placement {
        Some(placement) => (placement.linear, placement.offset),
        None => (schema::placement(spec.levels[0], 3), [0.0; 3]),
    };
    json!({
        "type": "sequence",
        "input": { "path": group, "name": schema::INTRINSIC },
        "output": { "name": SCENE_SYSTEM },
        "transformations": [
            { "type": "projectAxis", "droppedInputs": [0, 1] },
            schema::placed_transform(matrix, offset),
        ],
    })
}

fn fault(path: &Path, detail: String) -> Error {
    Error::Write {
        path: path.display().to_string(),
        detail,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::archive::{Block, Channel, Fill};
    use grana_base::sync::Cancel;
    use grana_core::{
        Calibration, Extent, Intensity, Level, NoData, Spacing, VoxelData, VoxelFormat,
        VoxelSemantics,
    };

    #[test]
    fn scene_writer_round_trips_two_placed_members_and_validate() {
        let root =
            std::env::temp_dir().join(format!("grana-scene-write-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let levels = [Level::new(
            Extent::new(4, 2, 2),
            Spacing::new(1.0, 1.0, 1.0),
        )];
        let channel = Channel {
            name: "DAPI",
            tint: [1.0, 1.0, 1.0],
            data: Intensity::new(0.0, 255.0),
            window: Intensity::new(0.0, 255.0),
            background: 0.0,
            color_table: None,
            illumination: None,
            appearance: None,
            no_data: NoData::U8(0),
            semantics: VoxelSemantics::Scalar,
        };
        let cancel = Cancel::new();
        let mut progress = |_: usize, _: usize| {};
        let mut writer = SceneWriter::create(&root).unwrap();
        for (group, placement, value) in [
            ("left", [-2.0f32, 0.0, 0.0], 1u8),
            ("right", [2.0, 0.0, 0.0], 2),
        ] {
            let fill = move |block: Block| -> Result<VoxelData, String> {
                Ok(VoxelData::U8(vec![value; block.voxels()]))
            };
            let mut spec = ImageSpec {
                name: group,
                channels: std::slice::from_ref(&channel),
                levels: &levels,
                placement,
                frames: 1,
                interval: Some(1.0),
                sample: VoxelFormat::U8,
                calibration: Calibration::Declared,
                orientations: [None; 3],
                fill: Fill::EveryLevel(&fill),
                cancel: &cancel,
                progress: &mut progress,
                sidecar: None,
                metadata: &[],
            };
            writer.image(group, &mut spec).unwrap();
        }
        writer.commit().unwrap();
        let report = crate::zarr::validate_store(&root).unwrap();
        assert_eq!(report.kind(), crate::zarr::ValidationKind::OmeZarr);
        assert_eq!(report.version(), "0.6");
        assert_eq!(report.extent(), [8, 2, 2]);
        assert_eq!(report.systems(), 1);
        assert_eq!(report.transforms(), 2);
        let scene = report.scene().expect("the scene reports its graph");
        assert_eq!(scene.members().len(), 2);
        assert!(scene.members().iter().all(|member| member.connected()));
        let lines = scene.lines();
        assert!(
            lines.iter().any(|line| line == "member left physical ok"),
            "{lines:?}"
        );
        assert!(
            lines
                .iter()
                .any(|line| line == "transform right:physical scene projectAxis>affine"),
            "{lines:?}"
        );
        let image = crate::zarr::Image::open(&root).unwrap();
        assert_eq!(image.pyramid().level(0).extent(), Extent::new(8, 2, 2));
        let data = image.read_region(0, 0, 0, 0..8, 0..2, 0..2).unwrap();
        let VoxelData::U8(values) = data else {
            panic!("expected uint8 scene voxels");
        };
        let at = |x: usize, y: usize, z: usize| values[x + 8 * (y + 2 * z)];
        assert_eq!(at(1, 0, 0), 1);
        assert_eq!(at(6, 1, 1), 2);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn scene_member_derived_coordinate_system_connects_to_the_scene() {
        let root = std::env::temp_dir().join(format!(
            "grana-scene-member-system-test-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        let levels = [Level::new(
            Extent::new(4, 2, 2),
            Spacing::new(1.0, 1.0, 1.0),
        )];
        let channel = Channel {
            name: "DAPI",
            tint: [1.0, 1.0, 1.0],
            data: Intensity::new(0.0, 255.0),
            window: Intensity::new(0.0, 255.0),
            background: 0.0,
            color_table: None,
            illumination: None,
            appearance: None,
            no_data: NoData::U8(0),
            semantics: VoxelSemantics::Scalar,
        };
        let cancel = Cancel::new();
        let fill = |block: Block| -> Result<VoxelData, String> {
            Ok(VoxelData::U8(vec![7; block.voxels()]))
        };
        let mut progress = |_: usize, _: usize| {};
        let mut spec = ImageSpec {
            name: "tile",
            channels: std::slice::from_ref(&channel),
            levels: &levels,
            placement: [0.0; 3],
            frames: 1,
            interval: Some(1.0),
            sample: VoxelFormat::U8,
            calibration: Calibration::Declared,
            orientations: [None; 3],
            fill: Fill::EveryLevel(&fill),
            cancel: &cancel,
            progress: &mut progress,
            sidecar: None,
            metadata: &[],
        };
        let mut writer = SceneWriter::create(&root).unwrap();
        writer.image("tile", &mut spec).unwrap();
        writer.commit().unwrap();
        let member_path = root.join("tile").join("zarr.json");
        let mut member: Value =
            serde_json::from_slice(&std::fs::read(&member_path).unwrap()).unwrap();
        let multiscale = &mut member["attributes"]["ome"]["multiscales"][0];
        let mut rotated = multiscale["coordinateSystems"][0].clone();
        rotated["name"] = Value::String("rotated".to_string());
        let axes = rotated["axes"].as_array().unwrap().len();
        multiscale["coordinateSystems"]
            .as_array_mut()
            .unwrap()
            .push(rotated);
        multiscale["coordinateTransformations"] = json!([{
            "type": "sequence",
            "input": { "name": "physical" },
            "output": { "name": "rotated" },
            "transformations": [{ "type": "translation", "translation": vec![0.0; axes] }],
        }]);
        std::fs::write(&member_path, serde_json::to_vec(&member).unwrap()).unwrap();
        let root_path = root.join("zarr.json");
        let mut document: Value =
            serde_json::from_slice(&std::fs::read(&root_path).unwrap()).unwrap();
        document["attributes"]["ome"]["scene"]["coordinateTransformations"][0]["input"]["name"] =
            Value::String("rotated".to_string());
        std::fs::write(&root_path, serde_json::to_vec(&document).unwrap()).unwrap();
        crate::zarr::consolidate::refresh(&root).unwrap();
        let report = crate::zarr::validate_store(&root).unwrap();
        let scene = report.scene().expect("the scene reports its graph");
        assert!(scene.members().iter().all(|member| member.connected()));
        let image = crate::zarr::Image::open(&root).unwrap();
        assert_eq!(image.pyramid().level(0).extent(), Extent::new(4, 2, 2));
        let data = image.read_region(0, 0, 0, 0..4, 0..2, 0..2).unwrap();
        let VoxelData::U8(values) = data else {
            panic!("expected uint8 scene voxels");
        };
        assert!(values.iter().all(|value| *value == 7));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn scene_writer_applies_a_physical_affine_placement() {
        let root =
            std::env::temp_dir().join(format!("grana-scene-placement-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let levels = [Level::new(
            Extent::new(4, 2, 2),
            Spacing::new(1.0, 1.0, 1.0),
        )];
        let channel = Channel {
            name: "DAPI",
            tint: [1.0, 1.0, 1.0],
            data: Intensity::new(0.0, 255.0),
            window: Intensity::new(0.0, 255.0),
            background: 0.0,
            color_table: None,
            illumination: None,
            appearance: None,
            no_data: NoData::U8(0),
            semantics: VoxelSemantics::Scalar,
        };
        let cancel = Cancel::new();
        let mut progress = |_: usize, _: usize| {};
        let mut writer = SceneWriter::create(&root).unwrap();
        for (group, placement, value) in [
            ("left", [-2.0f32, 0.0, 0.0], 1u8),
            ("right", [0.0, 0.0, 0.0], 2),
        ] {
            let fill = move |block: Block| -> Result<VoxelData, String> {
                Ok(VoxelData::U8(vec![value; block.voxels()]))
            };
            let mut spec = ImageSpec {
                name: group,
                channels: std::slice::from_ref(&channel),
                levels: &levels,
                placement,
                frames: 1,
                interval: Some(1.0),
                sample: VoxelFormat::U8,
                calibration: Calibration::Declared,
                orientations: [None; 3],
                fill: Fill::EveryLevel(&fill),
                cancel: &cancel,
                progress: &mut progress,
                sidecar: None,
                metadata: &[],
            };
            match group {
                "left" => writer.image(group, &mut spec).unwrap(),
                _ => writer
                    .placed_image(
                        group,
                        &mut spec,
                        ScenePlacement::physical(
                            [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
                            [2.0, 0.0, 0.0],
                        ),
                    )
                    .unwrap(),
            }
        }
        writer.commit().unwrap();
        let report = crate::zarr::validate_store(&root).unwrap();
        assert_eq!(report.extent(), [8, 2, 2]);
        let image = crate::zarr::Image::open(&root).unwrap();
        let VoxelData::U8(values) = image.read_region(0, 0, 0, 0..8, 0..2, 0..2).unwrap() else {
            panic!("expected uint8 scene voxels");
        };
        let at = |x: usize, y: usize, z: usize| values[x + 8 * (y + 2 * z)];
        assert_eq!(at(1, 0, 0), 1);
        assert_eq!(at(6, 1, 1), 2);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn scene_writer_round_trips_a_rotated_member() {
        let root =
            std::env::temp_dir().join(format!("grana-scene-rotation-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let basis = grana_core::Basis::new([[0.0, 1.0, 0.0], [-1.0, 0.0, 0.0], [0.0, 0.0, 1.0]]);
        let level = Level::of(Extent::new(4, 3, 2), basis);
        let levels = [level];
        let channel = Channel {
            name: "DAPI",
            tint: [1.0, 1.0, 1.0],
            data: Intensity::new(0.0, 255.0),
            window: Intensity::new(0.0, 255.0),
            background: 0.0,
            color_table: None,
            illumination: None,
            appearance: None,
            no_data: NoData::U8(0),
            semantics: VoxelSemantics::Scalar,
        };
        let cancel = Cancel::new();
        let fill = |block: Block| -> Result<VoxelData, String> {
            Ok(VoxelData::U8(vec![5; block.voxels()]))
        };
        let mut progress = |_: usize, _: usize| {};
        let mut writer = SceneWriter::create(&root).unwrap();
        let mut spec = ImageSpec {
            name: "rotated",
            channels: std::slice::from_ref(&channel),
            levels: &levels,
            placement: [10.0, 20.0, 30.0],
            frames: 1,
            interval: Some(1.0),
            sample: VoxelFormat::U8,
            calibration: Calibration::Declared,
            orientations: [None; 3],
            fill: Fill::EveryLevel(&fill),
            cancel: &cancel,
            progress: &mut progress,
            sidecar: None,
            metadata: &[],
        };
        writer.image("rotated", &mut spec).unwrap();
        writer.commit().unwrap();
        crate::zarr::validate_store(&root).unwrap();
        let image = crate::zarr::Image::open(&root).unwrap();
        let read = image.pyramid().level(0);
        for axis in 0..3 {
            for component in 0..3 {
                let got = read.basis().column(axis)[component];
                let want = level.basis().column(axis)[component];
                assert!((got - want).abs() < 1.0e-4, "{got} != {want}");
            }
        }
        for (got, want) in image
            .pyramid()
            .placement()
            .into_iter()
            .zip([10.0f32, 20.0, 30.0])
        {
            assert!((got - want).abs() < 1.0e-4, "{got} != {want}");
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    fn u8_channel() -> Channel<'static> {
        Channel {
            name: "DAPI",
            tint: [1.0, 1.0, 1.0],
            data: Intensity::new(0.0, 255.0),
            window: Intensity::new(0.0, 255.0),
            background: 0.0,
            color_table: None,
            illumination: None,
            appearance: None,
            no_data: NoData::U8(0),
            semantics: VoxelSemantics::Scalar,
        }
    }

    fn chunk_shape(path: &Path) -> Vec<u64> {
        fn find(value: &Value) -> Option<Vec<u64>> {
            match value {
                Value::Object(map) => {
                    if let Some(shape) = map.get("chunk_shape").and_then(Value::as_array) {
                        return Some(
                            shape
                                .iter()
                                .map(|entry| entry.as_u64().expect("a chunk shape is unsigned"))
                                .collect(),
                        );
                    }
                    map.values().find_map(find)
                }
                Value::Array(items) => items.iter().find_map(find),
                _ => None,
            }
        }
        let document: Value = serde_json::from_slice(
            &std::fs::read(path.join("tile/0/zarr.json")).expect("the level metadata exists"),
        )
        .unwrap();
        find(&document).expect("the level array declares its chunk shape")
    }

    #[test]
    fn scene_writer_resumes_verified_member_chunks_and_cleans_checkpoints() {
        for name in ["resume.ome.zarr", "resume.ozx"] {
            let root = std::env::temp_dir().join(format!(
                "grana-scene-resume-{}-{}",
                name.replace('.', "_"),
                std::process::id()
            ));
            let _ = std::fs::remove_dir_all(&root);
            std::fs::create_dir_all(&root).unwrap();
            let output = root.join(name);
            let levels = [Level::new(
                Extent::new(300, 20, 1),
                Spacing::new(1.0, 1.0, 1.0),
            )];
            let channel = u8_channel();
            let fingerprint = "scene-member-resume";
            let cancel = Cancel::new();
            let mut progress = |_: usize, _: usize| {};
            let mut writer =
                SceneWriter::resumable(&output, Resume::new(fingerprint, false), Some(40_960))
                    .unwrap();
            let mut interrupted = false;
            for (group, placement, value) in [
                ("left", [-150.0f32, 0.0, 0.0], 1u8),
                ("right", [150.0, 0.0, 0.0], 2u8),
            ] {
                let fill = move |block: Block| -> Result<VoxelData, String> {
                    if group == "left" && block.origin[0] > 0 {
                        return Err("interrupted".to_string());
                    }
                    Ok(VoxelData::U8(vec![value; block.voxels()]))
                };
                let mut spec = ImageSpec {
                    name: group,
                    channels: std::slice::from_ref(&channel),
                    levels: &levels,
                    placement,
                    frames: 1,
                    interval: Some(1.0),
                    sample: VoxelFormat::U8,
                    calibration: Calibration::Declared,
                    orientations: [None; 3],
                    fill: Fill::FinestLevel(&fill),
                    cancel: &cancel,
                    progress: &mut progress,
                    sidecar: None,
                    metadata: &[],
                };
                if let Err(error) = writer.image(group, &mut spec) {
                    assert!(error.to_string().contains("interrupted"), "{error}");
                    interrupted = true;
                    break;
                }
            }
            assert!(interrupted);
            drop(writer);
            assert!(!output.exists());
            assert!(crate::zarr::resume_chunks(&output, fingerprint) >= 1);
            let cancel = Cancel::new();
            let mut progress = |_: usize, _: usize| {};
            let mut writer =
                SceneWriter::resumable(&output, Resume::new(fingerprint, true), None).unwrap();
            for (group, placement, value) in [
                ("left", [-150.0f32, 0.0, 0.0], 1u8),
                ("right", [150.0, 0.0, 0.0], 2u8),
            ] {
                let fill = move |block: Block| -> Result<VoxelData, String> {
                    Ok(VoxelData::U8(vec![value; block.voxels()]))
                };
                let mut spec = ImageSpec {
                    name: group,
                    channels: std::slice::from_ref(&channel),
                    levels: &levels,
                    placement,
                    frames: 1,
                    interval: Some(1.0),
                    sample: VoxelFormat::U8,
                    calibration: Calibration::Declared,
                    orientations: [None; 3],
                    fill: Fill::FinestLevel(&fill),
                    cancel: &cancel,
                    progress: &mut progress,
                    sidecar: None,
                    metadata: &[],
                };
                writer.image(group, &mut spec).unwrap();
            }
            assert!(writer.resumed() >= 1);
            writer.commit().unwrap();
            assert_eq!(crate::zarr::resume_chunks(&output, fingerprint), 0);
            assert!(!crate::zarr::checkpoint_directory(&output).exists());
            crate::zarr::validate_store(&output).unwrap();
            let image = crate::zarr::Image::open(&output).unwrap();
            let extent = image.pyramid().level(0).extent();
            let data = image
                .read_region(0, 0, 0, 0..extent.x(), 0..extent.y(), 0..extent.z())
                .unwrap();
            assert!(data.value(0) > 0.0);
            assert!(data.value(data.voxel_count() - 1) > 0.0);
            let _ = std::fs::remove_dir_all(&root);
        }
    }

    #[test]
    fn scene_writer_shrinks_chunks_under_low_memory_and_rejects_tiny_budget() {
        let root =
            std::env::temp_dir().join(format!("grana-scene-budget-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let levels = [Level::new(
            Extent::new(300, 300, 1),
            Spacing::new(1.0, 1.0, 1.0),
        )];
        let channel = u8_channel();
        let cancel = Cancel::new();
        let write = |output: &Path, memory: Option<u64>| -> Result<(), String> {
            let fill = |block: Block| -> Result<VoxelData, String> {
                Ok(VoxelData::U8(vec![9; block.voxels()]))
            };
            let mut progress = |_: usize, _: usize| {};
            let mut spec = ImageSpec {
                name: "tile",
                channels: std::slice::from_ref(&channel),
                levels: &levels,
                placement: [0.0; 3],
                frames: 1,
                interval: Some(1.0),
                sample: VoxelFormat::U8,
                calibration: Calibration::Declared,
                orientations: [None; 3],
                fill: Fill::FinestLevel(&fill),
                cancel: &cancel,
                progress: &mut progress,
                sidecar: None,
                metadata: &[],
            };
            let mut writer =
                SceneWriter::create_budgeted(output, memory).map_err(|error| error.to_string())?;
            writer
                .image("tile", &mut spec)
                .map_err(|error| error.to_string())?;
            writer.commit().map_err(|error| error.to_string())?;
            Ok(())
        };
        let tiny = root.join("tiny.ome.zarr");
        let error = write(&tiny, Some(1)).unwrap_err();
        assert!(error.contains("memory budget"), "{error}");
        assert!(!tiny.exists());
        let low = root.join("low.ome.zarr");
        let high = root.join("high.ome.zarr");
        write(&low, Some(300 * 1024)).unwrap();
        write(&high, None).unwrap();
        crate::zarr::validate_store(&low).unwrap();
        crate::zarr::validate_store(&high).unwrap();
        let low_shape = chunk_shape(&low);
        let high_shape = chunk_shape(&high);
        assert_ne!(low_shape, high_shape, "{low_shape:?} == {high_shape:?}");
        assert!(low_shape[3] * low_shape[4] < high_shape[3] * high_shape[4]);
        let _ = std::fs::remove_dir_all(&root);
    }
}
