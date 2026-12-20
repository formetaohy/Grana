use std::collections::HashSet;
use std::path::{Path, PathBuf};

use grana_archive::ImageSpec;
use serde_json::{Value, json};

use crate::zarr::Error;
use crate::zarr::hcs;
use crate::zarr::naming;
use crate::zarr::ozx;
use crate::zarr::schema;
use crate::zarr::write;

const SCENE_SYSTEM: &str = "scene";

pub struct SceneWriter {
    root: PathBuf,
    staging: PathBuf,
    atomic: Option<grana_file::Atomic>,
    cleanup: Option<PathBuf>,
    archive: bool,
    members: HashSet<String>,
    transforms: Vec<Value>,
    axes: Option<Vec<Value>>,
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
        let archive = ozx::is_archive(path);
        if archive {
            if path.is_dir() {
                return Err(fault(path, "the destination is a folder".to_string()));
            }
            let staging = ozx::staging_path(path).map_err(|detail| fault(path, detail))?;
            return Ok(Self {
                root: path.to_path_buf(),
                staging: staging.clone(),
                atomic: None,
                cleanup: Some(staging),
                archive: true,
                members: HashSet::new(),
                transforms: Vec::new(),
                axes: None,
            });
        }
        if path.is_file() {
            return Err(fault(path, "the destination is a file".to_string()));
        }
        let atomic =
            grana_file::Atomic::directory(path).map_err(|error| fault(path, error.to_string()))?;
        let staging = atomic.staging().to_path_buf();
        Ok(Self {
            root: path.to_path_buf(),
            staging,
            atomic: Some(atomic),
            cleanup: None,
            archive: false,
            members: HashSet::new(),
            transforms: Vec::new(),
            axes: None,
        })
    }

    pub fn image(&mut self, group: &str, spec: &mut ImageSpec<'_>) -> Result<(), Error> {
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
            let matrix = schema::placement(spec.levels[0], 3);
            let orientations = schema::oriented(spec.orientations, matrix, 3);
            self.axes = Some(schema::display_axes(3, measured, orientations));
        }
        self.transforms.push(member_transform(group, spec));
        write::build_group(&self.staging, &hcs::join("/", group), spec, None, None)
            .map_err(|detail| fault(&self.root, detail))
    }

    pub fn commit(mut self) -> Result<u64, Error> {
        if self.members.is_empty() {
            return Err(fault(
                &self.root,
                "a scene holds at least one member image".to_string(),
            ));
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
        Ok(bytes)
    }
}

fn member_transform(group: &str, spec: &ImageSpec<'_>) -> Value {
    let matrix = schema::placement(spec.levels[0], 3);
    json!({
        "type": "sequence",
        "input": { "path": group, "name": schema::INTRINSIC },
        "output": { "name": SCENE_SYSTEM },
        "transformations": [
            { "type": "projectAxis", "droppedInputs": [0, 1], "createdOutputs": [] },
            schema::spatial_transform(matrix, 3),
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
    use grana_archive::{Block, Channel, Fill};
    use grana_sync::Cancel;
    use grana_volume::{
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
    fn scene_writer_round_trips_a_rotated_member() {
        let root =
            std::env::temp_dir().join(format!("grana-scene-rotation-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let basis = grana_volume::Basis::new([[0.0, 1.0, 0.0], [-1.0, 0.0, 0.0], [0.0, 0.0, 1.0]]);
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
}
