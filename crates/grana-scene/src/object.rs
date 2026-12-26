use std::sync::Arc;

use grana_core::{Reach, Spacing, Stretch};
use grana_geometry::{Bounds, PackedMesh};
use grana_measure::{Dimension, Measurement, Objects};
use grana_object::{
    CellParams, CellSet, FilamentParams, FilamentSet, IntensityTable, ObjectAnchor, ObjectId,
    ObjectIdSource, ObjectIds, Shape, SpineParams, SpineSet, Spot, SpotParams, SpotSet,
    SurfaceFilter, SurfaceParams, SurfaceSet, Threshold, TrackDetection, TrackEvents, TrackParams,
};

const SPOT_STEP: f32 = 8.0;
const SURFACE_STEP: f32 = 12.0;
const FILAMENT_STEP: f32 = 12.0;
const SPINE_STEP: f32 = 8.0;
const SPOT_THICKNESS: f32 = 1.0;
const SURFACE_THICKNESS: f32 = 2.0;
const FILAMENT_THICKNESS: f32 = 1.0;
const SPINE_THICKNESS: f32 = 0.5;
const MAX_GAP: u32 = 1;
const DIVISION_SCALE: f32 = 2.0;
const SPOT_DIAMETER: f32 = 4.0;
const SPOT_CONTRAST: f32 = 0.25;
const SURFACE_THRESHOLD: f32 = 0.5;
const SURFACE_GRAIN: f32 = 1.0;
const SURFACE_SPLIT: f32 = 0.2;
const SURFACE_MIN_VOLUME: f32 = 10.0;
const SURFACE_OPENING: f32 = 0.0;
const SURFACE_CLOSING: f32 = 0.0;
const SURFACE_MIN_SPHERICITY: f32 = 0.0;
const SURFACE_MIN_MEAN_INTENSITY: f32 = 0.0;
const FILAMENT_THRESHOLD: f32 = 0.5;
const FILAMENT_MIN_LENGTH: f32 = 2.0;
const CELL_REACH: f32 = 2.0;
const CELL_GRAIN: f32 = 3.0;
const TRACK_EXTENT_FLOOR: f32 = 1.0e-3;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ObjectKind {
    Spots,
    Surfaces,
    Filaments,
    Cells,
    Spines,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ParamScale {
    Voxel(f32),
    World(f32),
    Absolute(f32),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ParamAxis {
    X,
    Y,
    Z,
    Scalar,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ParamField {
    pub label: &'static str,
    pub unit: Dimension,
    pub minimum: ParamScale,
    pub maximum: ParamScale,
    pub axis: ParamAxis,
    pub logarithmic: bool,
}

const SPOT_FIELDS: [ParamField; SpotParams::FIELD_COUNT] = [
    ParamField {
        label: "diameter",
        unit: Dimension::Length,
        minimum: ParamScale::Voxel(1.0),
        maximum: ParamScale::Voxel(16.0),
        axis: ParamAxis::X,
        logarithmic: true,
    },
    ParamField {
        label: "diameter",
        unit: Dimension::Length,
        minimum: ParamScale::Voxel(1.0),
        maximum: ParamScale::Voxel(16.0),
        axis: ParamAxis::Y,
        logarithmic: true,
    },
    ParamField {
        label: "diameter",
        unit: Dimension::Length,
        minimum: ParamScale::Voxel(1.0),
        maximum: ParamScale::Voxel(16.0),
        axis: ParamAxis::Z,
        logarithmic: true,
    },
    ParamField {
        label: "contrast",
        unit: Dimension::Count,
        minimum: ParamScale::Absolute(0.0),
        maximum: ParamScale::Absolute(4.0),
        axis: ParamAxis::Scalar,
        logarithmic: false,
    },
];

const SURFACE_FIELDS: [ParamField; SurfaceParams::FIELD_COUNT] = [
    ParamField {
        label: "threshold",
        unit: Dimension::Count,
        minimum: ParamScale::Absolute(0.0),
        maximum: ParamScale::Absolute(1.0),
        axis: ParamAxis::Scalar,
        logarithmic: false,
    },
    ParamField {
        label: "grain",
        unit: Dimension::Length,
        minimum: ParamScale::Absolute(0.0),
        maximum: ParamScale::Voxel(3.0),
        axis: ParamAxis::X,
        logarithmic: false,
    },
    ParamField {
        label: "grain",
        unit: Dimension::Length,
        minimum: ParamScale::Absolute(0.0),
        maximum: ParamScale::Voxel(3.0),
        axis: ParamAxis::Y,
        logarithmic: false,
    },
    ParamField {
        label: "grain",
        unit: Dimension::Length,
        minimum: ParamScale::Absolute(0.0),
        maximum: ParamScale::Voxel(3.0),
        axis: ParamAxis::Z,
        logarithmic: false,
    },
    ParamField {
        label: "splitting",
        unit: Dimension::Ratio,
        minimum: ParamScale::Absolute(0.0),
        maximum: ParamScale::Absolute(1.0),
        axis: ParamAxis::Scalar,
        logarithmic: false,
    },
    ParamField {
        label: "min volume",
        unit: Dimension::Volume,
        minimum: ParamScale::Absolute(0.0),
        maximum: ParamScale::Absolute(200.0),
        axis: ParamAxis::Scalar,
        logarithmic: false,
    },
    ParamField {
        label: "opening radius",
        unit: Dimension::Length,
        minimum: ParamScale::Absolute(0.0),
        maximum: ParamScale::Voxel(8.0),
        axis: ParamAxis::Scalar,
        logarithmic: false,
    },
    ParamField {
        label: "closing radius",
        unit: Dimension::Length,
        minimum: ParamScale::Absolute(0.0),
        maximum: ParamScale::Voxel(8.0),
        axis: ParamAxis::Scalar,
        logarithmic: false,
    },
    ParamField {
        label: "min sphericity",
        unit: Dimension::Ratio,
        minimum: ParamScale::Absolute(0.0),
        maximum: ParamScale::Absolute(1.0),
        axis: ParamAxis::Scalar,
        logarithmic: false,
    },
    ParamField {
        label: "min mean intensity",
        unit: Dimension::Ratio,
        minimum: ParamScale::Absolute(0.0),
        maximum: ParamScale::Absolute(1.0),
        axis: ParamAxis::Scalar,
        logarithmic: false,
    },
];

const FILAMENT_FIELDS: [ParamField; FilamentParams::FIELD_COUNT] = [
    ParamField {
        label: "threshold",
        unit: Dimension::Count,
        minimum: ParamScale::Absolute(0.0),
        maximum: ParamScale::Absolute(1.0),
        axis: ParamAxis::Scalar,
        logarithmic: false,
    },
    ParamField {
        label: "min length",
        unit: Dimension::Length,
        minimum: ParamScale::Voxel(1.0),
        maximum: ParamScale::World(0.25),
        axis: ParamAxis::Scalar,
        logarithmic: true,
    },
    ParamField {
        label: "min diameter",
        unit: Dimension::Length,
        minimum: ParamScale::Absolute(0.0),
        maximum: ParamScale::World(0.25),
        axis: ParamAxis::Scalar,
        logarithmic: false,
    },
    ParamField {
        label: "max diameter",
        unit: Dimension::Length,
        minimum: ParamScale::Absolute(0.0),
        maximum: ParamScale::World(0.25),
        axis: ParamAxis::Scalar,
        logarithmic: false,
    },
];

const SPINE_FIELDS: [ParamField; SpineParams::FIELD_COUNT] = [];

const CELL_FIELDS: [ParamField; CellParams::FIELD_COUNT] = [
    ParamField {
        label: "reach",
        unit: Dimension::Ratio,
        minimum: ParamScale::Absolute(0.5),
        maximum: ParamScale::Absolute(4.0),
        axis: ParamAxis::Scalar,
        logarithmic: false,
    },
    ParamField {
        label: "grain",
        unit: Dimension::Length,
        minimum: ParamScale::Absolute(0.0),
        maximum: ParamScale::Voxel(3.0),
        axis: ParamAxis::X,
        logarithmic: false,
    },
    ParamField {
        label: "grain",
        unit: Dimension::Length,
        minimum: ParamScale::Absolute(0.0),
        maximum: ParamScale::Voxel(3.0),
        axis: ParamAxis::Y,
        logarithmic: false,
    },
    ParamField {
        label: "grain",
        unit: Dimension::Length,
        minimum: ParamScale::Absolute(0.0),
        maximum: ParamScale::Voxel(3.0),
        axis: ParamAxis::Z,
        logarithmic: false,
    },
];

impl ObjectKind {
    pub const COUNT: usize = 5;

    pub fn name(self) -> &'static str {
        match self {
            Self::Spots => "Spots",
            Self::Surfaces => "Surfaces",
            Self::Filaments => "Filaments",
            Self::Cells => "Cells",
            Self::Spines => "Spines",
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            Self::Spots => "spots",
            Self::Surfaces => "surfaces",
            Self::Filaments => "filaments",
            Self::Cells => "cells",
            Self::Spines => "spines",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        match key {
            "spots" => Some(Self::Spots),
            "surfaces" => Some(Self::Surfaces),
            "filaments" => Some(Self::Filaments),
            "cells" => Some(Self::Cells),
            "spines" => Some(Self::Spines),
            _ => None,
        }
    }

    pub fn noun(self) -> &'static str {
        match self {
            Self::Spots => "spot",
            Self::Surfaces => "object",
            Self::Filaments => "filament",
            Self::Cells => "cell",
            Self::Spines => "spine",
        }
    }

    pub fn count_noun(self) -> &'static str {
        match self {
            Self::Spots => "spots",
            Self::Surfaces => "objects",
            Self::Filaments => "filaments",
            Self::Cells => "cells",
            Self::Spines => "spines",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            Self::Spots => "detects intensity maxima in",
            Self::Surfaces => "extracts connected surfaces of",
            Self::Filaments => "traces centerlines through",
            Self::Cells => "grows cell bodies around the nuclei in",
            Self::Spines => "detects spines along",
        }
    }

    pub fn index(self) -> usize {
        match self {
            Self::Spots => 0,
            Self::Surfaces => 1,
            Self::Filaments => 2,
            Self::Cells => 3,
            Self::Spines => 4,
        }
    }

    pub fn measurements(self, channels: usize) -> Vec<Measurement> {
        match self {
            Self::Spots => Measurement::spots(channels),
            Self::Surfaces => Measurement::surfaces(channels),
            Self::Filaments => Measurement::filaments(channels),
            Self::Cells => Measurement::cells(channels),
            Self::Spines => Measurement::spines(channels),
        }
    }

    pub fn fields(self) -> &'static [ParamField] {
        match self {
            Self::Spots => &SPOT_FIELDS,
            Self::Surfaces => &SURFACE_FIELDS,
            Self::Filaments => &FILAMENT_FIELDS,
            Self::Cells => &CELL_FIELDS,
            Self::Spines => &SPINE_FIELDS,
        }
    }

    pub fn default_params(self, spacing: Spacing) -> ObjectParams {
        match self {
            Self::Spots => {
                let lateral = SPOT_DIAMETER * spacing.x().min(spacing.y());
                let depth = lateral.max(grana_object::RADIUS_PER_SIGMA * spacing.z());
                ObjectParams::Spots(SpotParams::new(Reach::new(lateral, depth), SPOT_CONTRAST))
            }
            Self::Surfaces => ObjectParams::Surfaces(SurfaceParams::new(
                Threshold::local(SURFACE_THRESHOLD),
                Reach::voxels(spacing, SURFACE_GRAIN),
                SURFACE_SPLIT,
                SURFACE_MIN_VOLUME,
                SurfaceFilter::new(
                    SURFACE_OPENING * spacing.min_element(),
                    SURFACE_CLOSING * spacing.min_element(),
                    SURFACE_MIN_SPHERICITY,
                    SURFACE_MIN_MEAN_INTENSITY,
                ),
            )),
            Self::Filaments => ObjectParams::Filaments(FilamentParams::new(
                Threshold::local(FILAMENT_THRESHOLD),
                FILAMENT_MIN_LENGTH,
                0.0,
                f32::INFINITY,
            )),
            Self::Cells => ObjectParams::Cells(CellParams::new(
                CELL_REACH,
                Reach::voxels(spacing, CELL_GRAIN),
            )),
            Self::Spines => ObjectParams::Spines(SpineParams),
        }
    }

    pub fn track_style(self, spacing: Spacing) -> TrackStyle {
        let voxel = spacing.min_element();
        let (voxels, thickness, division) = match self {
            Self::Spots => (SPOT_STEP, SPOT_THICKNESS, true),
            Self::Surfaces | Self::Cells => (SURFACE_STEP, SURFACE_THICKNESS, true),
            Self::Filaments => (FILAMENT_STEP, FILAMENT_THICKNESS, false),
            Self::Spines => (SPINE_STEP, SPINE_THICKNESS, false),
        };
        let step = Reach::voxels(spacing, voxels);
        TrackStyle::new(
            TrackParams::new(
                step,
                MAX_GAP,
                TrackEvents::new(
                    division,
                    Reach::voxels(spacing, DIVISION_SCALE * voxels),
                    false,
                    step,
                    0.0,
                ),
            ),
            thickness * voxel,
        )
    }
}

fn extent(bounds: Bounds) -> [f32; 3] {
    bounds
        .size()
        .map(|value| 0.5 * value.max(TRACK_EXTENT_FLOOR))
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TrackStyle {
    params: TrackParams,
    thickness: f32,
    visible: bool,
}

impl TrackStyle {
    pub fn new(params: TrackParams, thickness: f32) -> Self {
        assert!(
            thickness.is_finite() && thickness > 0.0,
            "a track tube is a positive thickness"
        );
        Self {
            params,
            thickness,
            visible: true,
        }
    }

    pub fn params(self) -> TrackParams {
        self.params
    }

    pub fn thickness(self) -> f32 {
        self.thickness
    }

    pub fn visible(self) -> bool {
        self.visible
    }

    pub fn set_visible(&mut self, visible: bool) {
        self.visible = visible;
    }

    pub fn scaled(self, stretch: Stretch) -> Self {
        let thickness = match stretch.scalar() {
            Some(factor) => self.thickness * factor,
            None => self.thickness,
        };
        Self {
            params: self.params.scaled(stretch),
            thickness,
            visible: self.visible,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ObjectParams {
    Spots(SpotParams),
    Surfaces(SurfaceParams),
    Filaments(FilamentParams),
    Cells(CellParams),
    Spines(SpineParams),
}

impl ObjectParams {
    pub fn kind(self) -> ObjectKind {
        match self {
            Self::Spots(_) => ObjectKind::Spots,
            Self::Surfaces(_) => ObjectKind::Surfaces,
            Self::Filaments(_) => ObjectKind::Filaments,
            Self::Cells(_) => ObjectKind::Cells,
            Self::Spines(_) => ObjectKind::Spines,
        }
    }

    pub fn value(&self, index: usize) -> Option<f32> {
        match self {
            Self::Spots(params) => params.field(index),
            Self::Surfaces(params) => params.field(index),
            Self::Filaments(params) => params.field(index),
            Self::Cells(params) => params.field(index),
            Self::Spines(_) => None,
        }
    }

    pub fn set_value(&mut self, index: usize, value: f32) -> bool {
        match self {
            Self::Spots(params) => params.set_field(index, value),
            Self::Surfaces(params) => params.set_field(index, value),
            Self::Filaments(params) => params.set_field(index, value),
            Self::Cells(params) => params.set_field(index, value),
            Self::Spines(_) => false,
        }
    }

    pub fn threshold(&self) -> Option<Threshold> {
        match self {
            Self::Spots(_) | Self::Cells(_) | Self::Spines(_) => None,
            Self::Surfaces(params) => Some(params.threshold()),
            Self::Filaments(params) => Some(params.threshold()),
        }
    }

    pub fn set_threshold(&mut self, threshold: Threshold) -> bool {
        match self {
            Self::Spots(_) | Self::Cells(_) | Self::Spines(_) => false,
            Self::Surfaces(params) => params.set_threshold(threshold),
            Self::Filaments(params) => params.set_threshold(threshold),
        }
    }

    pub fn scaled(self, stretch: Stretch) -> Self {
        match self {
            Self::Spots(params) => Self::Spots(SpotParams::new(
                params.diameter().scaled(stretch),
                params.threshold(),
            )),
            Self::Surfaces(params) => Self::Surfaces(
                SurfaceParams::new(
                    params.threshold(),
                    params.grain().scaled(stretch),
                    params.split(),
                    params.min_volume() * stretch.volume(),
                    params.filter().scaled(stretch),
                )
                .with_polarity(params.polarity()),
            ),
            Self::Filaments(params) => Self::Filaments(params.scaled(stretch)),
            Self::Cells(params) => Self::Cells(CellParams::new(
                params.reach(),
                params.grain().scaled(stretch),
            )),
            Self::Spines(_) => Self::Spines(SpineParams),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum ObjectFrame {
    Spots(Arc<SpotSet>),
    Surfaces(SurfaceSet),
    Filaments(FilamentSet),
    Cells(CellSet),
    Spines(SpineSet),
}

impl ObjectFrame {
    pub fn scaled(&self, stretch: Stretch) -> Result<Self, grana_base::fault::Fault> {
        Ok(match self {
            Self::Spots(set) => Self::Spots(Arc::new(set.scaled(stretch))),
            Self::Surfaces(set) => Self::Surfaces(
                set.scaled(stretch)
                    .map_err(|error| grana_base::fault::Fault::external(error.to_string()))?,
            ),
            Self::Filaments(set) => Self::Filaments(set.scaled(stretch)?),
            Self::Cells(_) => {
                return Err(grana_base::fault::Fault::CellRescale);
            }
            Self::Spines(set) => Self::Spines(set.scaled(stretch)?),
        })
    }

    pub fn ids(&self) -> &ObjectIds {
        match self {
            Self::Spots(set) => set.ids(),
            Self::Surfaces(set) => set.ids(),
            Self::Filaments(set) => set.ids(),
            Self::Cells(set) => set.ids(),
            Self::Spines(set) => set.ids(),
        }
    }

    pub fn sources(&self) -> &[u32] {
        match self {
            Self::Spots(set) => set.sources(),
            Self::Surfaces(set) => set.sources(),
            Self::Filaments(set) => set.sources(),
            Self::Cells(set) => set.bodies().sources(),
            Self::Spines(set) => set.sources(),
        }
    }

    pub fn source(&self, object: usize) -> Option<u32> {
        self.sources().get(object).copied()
    }

    pub fn label_map(&self) -> Option<&std::sync::Arc<grana_object::VoxelLabels>> {
        match self {
            Self::Surfaces(set) => set.label_map(),
            Self::Cells(set) => set.bodies().label_map(),
            Self::Spots(_) | Self::Filaments(_) | Self::Spines(_) => None,
        }
    }

    pub fn id_of(&self, object: usize) -> Option<ObjectId> {
        self.ids().get(object)
    }

    pub fn index_of(&self, id: ObjectId) -> Option<usize> {
        self.ids().index_of(id)
    }

    pub fn reidentified(&self, ids: ObjectIds) -> Self {
        assert_eq!(
            ids.len(),
            self.object_count(),
            "a reidentified frame names every object it holds"
        );
        match self {
            Self::Spots(set) => Self::Spots(Arc::new(set.reidentified(ids))),
            Self::Surfaces(set) => Self::Surfaces(set.reidentified(ids)),
            Self::Filaments(set) => Self::Filaments(set.reidentified(ids)),
            Self::Cells(set) => Self::Cells(set.reidentified(ids)),
            Self::Spines(set) => Self::Spines(set.reidentified(ids)),
        }
    }

    pub fn committed(&self, ids: &ObjectIdSource) -> Self {
        self.reidentified(ids.commit(self.object_count()))
    }

    pub fn anchors(&self) -> Vec<ObjectAnchor> {
        match self {
            Self::Spots(set) => set
                .spots()
                .iter()
                .map(|spot| {
                    let center = spot.center();
                    let reach =
                        [0, 1, 2].map(|axis| spot.sigma()[axis] * grana_object::RADIUS_PER_SIGMA);
                    ObjectAnchor::new(
                        center,
                        Bounds::new(
                            [0, 1, 2].map(|axis| center[axis] - reach[axis]),
                            [0, 1, 2].map(|axis| center[axis] + reach[axis]),
                        ),
                    )
                })
                .collect(),
            Self::Surfaces(set) => set
                .objects()
                .iter()
                .map(|statistics| ObjectAnchor::new(statistics.centroid(), statistics.bounds()))
                .collect(),
            Self::Filaments(set) => set
                .objects()
                .iter()
                .map(|statistics| ObjectAnchor::new(statistics.centroid(), statistics.bounds()))
                .collect(),
            Self::Cells(set) => set
                .bodies()
                .objects()
                .iter()
                .map(|statistics| ObjectAnchor::new(statistics.centroid(), statistics.bounds()))
                .collect(),
            Self::Spines(set) => set
                .objects()
                .iter()
                .map(|statistics| ObjectAnchor::new(statistics.centroid(), statistics.bounds()))
                .collect(),
        }
    }

    pub fn kind(&self) -> ObjectKind {
        match self {
            Self::Spots(_) => ObjectKind::Spots,
            Self::Surfaces(_) => ObjectKind::Surfaces,
            Self::Filaments(_) => ObjectKind::Filaments,
            Self::Cells(_) => ObjectKind::Cells,
            Self::Spines(_) => ObjectKind::Spines,
        }
    }

    pub fn level(&self) -> usize {
        match self {
            Self::Spots(set) => set.level(),
            Self::Surfaces(set) => set.level(),
            Self::Filaments(set) => set.level(),
            Self::Cells(set) => set.level(),
            Self::Spines(set) => set.level(),
        }
    }

    pub fn object_count(&self) -> usize {
        match self {
            Self::Spots(set) => set.len(),
            Self::Surfaces(set) => set.object_count(),
            Self::Filaments(set) => set.object_count(),
            Self::Cells(set) => set.object_count(),
            Self::Spines(set) => set.object_count(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.object_count() == 0
    }

    pub fn spots(&self) -> Option<&SpotSet> {
        match self {
            Self::Spots(set) => Some(set),
            Self::Surfaces(_) | Self::Filaments(_) | Self::Cells(_) | Self::Spines(_) => None,
        }
    }

    pub fn geometry(&self) -> Result<Option<Arc<PackedMesh>>, grana_geometry::Error> {
        Ok(match self {
            Self::Spots(set) => set.polygon_mesh(),
            Self::Surfaces(set) => Some(set.geometry()?),
            Self::Filaments(set) => Some(set.geometry()?),
            Self::Cells(set) => Some(set.geometry()?),
            Self::Spines(set) => Some(set.geometry()?),
        })
    }

    pub fn export_mesh(&self) -> Result<Option<Arc<PackedMesh>>, grana_geometry::Error> {
        Ok(match self {
            Self::Spots(set) => set.ellipsoid_mesh(),
            _ => self.geometry()?,
        })
    }

    pub fn shape(&self) -> Result<Shape, grana_geometry::Error> {
        Ok(match self {
            Self::Spots(set) => Shape::spots(set.shared_spots()),
            Self::Surfaces(set) => Shape::mesh(set.geometry()?),
            Self::Filaments(set) => Shape::mesh(set.geometry()?),
            Self::Cells(set) => Shape::mesh(set.geometry()?),
            Self::Spines(set) => Shape::mesh(set.geometry()?),
        })
    }

    pub fn intensities(&self) -> &IntensityTable {
        match self {
            Self::Spots(set) => set.intensities(),
            Self::Surfaces(set) => set.intensities(),
            Self::Filaments(set) => set.intensities(),
            Self::Cells(set) => set.intensities(),
            Self::Spines(set) => set.intensities(),
        }
    }

    pub fn objects(&self) -> Objects<'_> {
        match self {
            Self::Spots(set) => Objects::Spots(set),
            Self::Surfaces(set) => Objects::Surfaces(set),
            Self::Filaments(set) => Objects::Filaments(set),
            Self::Cells(set) => Objects::Cells(set),
            Self::Spines(set) => Objects::Spines(set),
        }
    }

    pub fn centroids(&self) -> Vec<[f32; 3]> {
        match self {
            Self::Spots(set) => set.spots().iter().map(|spot| spot.center()).collect(),
            Self::Surfaces(set) => set
                .objects()
                .iter()
                .map(|object| object.centroid())
                .collect(),
            Self::Filaments(set) => set
                .objects()
                .iter()
                .map(|object| object.centroid())
                .collect(),
            Self::Cells(set) => set
                .bodies()
                .objects()
                .iter()
                .map(|object| object.centroid())
                .collect(),
            Self::Spines(set) => set
                .objects()
                .iter()
                .map(|object| object.centroid())
                .collect(),
        }
    }

    pub fn detections(&self) -> Vec<TrackDetection> {
        let ids = self.ids();
        let id = |object: usize| {
            ids.get(object)
                .expect("a detection names an object of its frame")
        };
        match self {
            Self::Spots(set) => set
                .spots()
                .iter()
                .enumerate()
                .map(|(object, spot)| TrackDetection::new(id(object), spot.center(), spot.radii()))
                .collect(),
            Self::Surfaces(set) => set
                .objects()
                .iter()
                .enumerate()
                .map(|(object, held)| {
                    TrackDetection::new(id(object), held.centroid(), extent(held.bounds()))
                })
                .collect(),
            Self::Filaments(set) => set
                .objects()
                .iter()
                .enumerate()
                .map(|(object, held)| {
                    TrackDetection::new(
                        id(object),
                        held.centroid(),
                        [(0.5 * held.diameter()) as f32; 3],
                    )
                })
                .collect(),
            Self::Cells(set) => set
                .bodies()
                .objects()
                .iter()
                .enumerate()
                .map(|(object, held)| {
                    TrackDetection::new(id(object), held.centroid(), extent(held.bounds()))
                })
                .collect(),
            Self::Spines(set) => set
                .objects()
                .iter()
                .enumerate()
                .map(|(object, held)| {
                    TrackDetection::new(id(object), held.centroid(), extent(held.bounds()))
                })
                .collect(),
        }
    }

    pub fn spots_of(&self) -> &[Spot] {
        match self {
            Self::Spots(set) => set.spots(),
            Self::Surfaces(_) | Self::Filaments(_) | Self::Cells(_) | Self::Spines(_) => &[],
        }
    }

    pub fn morph_profile(
        &self,
        object: usize,
        axis: grana_object::MorphAxis,
        station: Option<usize>,
    ) -> Result<Option<grana_object::MorphProfile>, grana_base::fault::Fault> {
        let fault =
            |error: grana_geometry::Error| grana_base::fault::Fault::external(error.to_string());
        let mesh = |mesh: Result<Arc<PackedMesh>, grana_geometry::Error>| mesh.map_err(fault);
        Ok(match self {
            Self::Spots(set) => set
                .spots()
                .get(object)
                .map(|spot| grana_object::spot_profile(spot, axis, station)),
            Self::Surfaces(set) if object >= set.object_count() => None,
            Self::Surfaces(set) => {
                let geometry = mesh(set.geometry())?;
                grana_object::mesh_profile(&geometry, object, axis, station)
            }
            Self::Cells(set) if object >= set.object_count() => None,
            Self::Cells(set) => {
                let geometry = mesh(set.bodies().geometry())?;
                grana_object::mesh_profile(&geometry, object, axis, station)
            }
            Self::Filaments(set) if object >= set.object_count() => None,
            Self::Filaments(set) => {
                let geometry = mesh(set.geometry())?;
                grana_object::mesh_profile(&geometry, object, axis, station)
            }
            Self::Spines(set) if object >= set.object_count() => None,
            Self::Spines(set) => {
                let geometry = mesh(set.geometry())?;
                grana_object::mesh_profile(&geometry, object, axis, station)
            }
        })
    }

    pub fn morph_section(
        &self,
        object: usize,
        direction: [f32; 3],
        start: [f32; 3],
        offset: f32,
    ) -> Result<Option<Vec<Vec<[f32; 2]>>>, grana_base::fault::Fault> {
        let fault =
            |error: grana_geometry::Error| grana_base::fault::Fault::external(error.to_string());
        let mesh = |mesh: Result<Arc<PackedMesh>, grana_geometry::Error>| mesh.map_err(fault);
        Ok(match self {
            Self::Spots(set) => set
                .spots()
                .get(object)
                .map(|spot| grana_object::spot_section(spot, direction, start, offset)),
            Self::Surfaces(set) if object >= set.object_count() => None,
            Self::Surfaces(set) => {
                let geometry = mesh(set.geometry())?;
                grana_object::mesh_section(&geometry, object, direction, start, offset)
            }
            Self::Cells(set) if object >= set.object_count() => None,
            Self::Cells(set) => {
                let geometry = mesh(set.bodies().geometry())?;
                grana_object::mesh_section(&geometry, object, direction, start, offset)
            }
            Self::Filaments(set) if object >= set.object_count() => None,
            Self::Filaments(set) => {
                let geometry = mesh(set.geometry())?;
                grana_object::mesh_section(&geometry, object, direction, start, offset)
            }
            Self::Spines(set) if object >= set.object_count() => None,
            Self::Spines(set) => {
                let geometry = mesh(set.geometry())?;
                grana_object::mesh_section(&geometry, object, direction, start, offset)
            }
        })
    }

    pub fn without(&self, object: usize) -> Result<Option<Self>, grana_geometry::Error> {
        if object >= self.object_count() {
            return Ok(None);
        }
        Ok(match self {
            Self::Spots(set) => set.without(object).map(|set| Self::Spots(Arc::new(set))),
            Self::Surfaces(set) => set.without(object)?.map(Self::Surfaces),
            Self::Filaments(set) => set.without(object)?.map(Self::Filaments),
            Self::Cells(set) => set.without(object)?.map(Self::Cells),
            Self::Spines(set) => set.without(object)?.map(Self::Spines),
        })
    }

    pub fn retain(&self, keep: &[bool]) -> Result<Option<Self>, grana_geometry::Error> {
        assert_eq!(
            keep.len(),
            self.object_count(),
            "the kept objects cover every object of the frame"
        );
        let kept = keep.iter().filter(|kept| **kept).count();
        if kept == 0 {
            return Ok(None);
        }
        if kept == keep.len() {
            return Ok(Some(self.clone()));
        }
        Ok(Some(match self {
            Self::Spots(set) => Self::Spots(Arc::new(set.retain(keep))),
            Self::Surfaces(set) => Self::Surfaces(set.retain(keep)?),
            Self::Filaments(set) => Self::Filaments(set.retain(keep)?),
            Self::Cells(set) => Self::Cells(set.retain(keep)?),
            Self::Spines(set) => Self::Spines(set.retain(keep)?),
        }))
    }

    pub fn merge(&self, other: &Self) -> Result<Self, grana_base::fault::Fault> {
        Ok(match (self, other) {
            (Self::Spots(carried), Self::Spots(absorbed)) => {
                Self::Spots(Arc::new(carried.merge(absorbed)))
            }
            (Self::Surfaces(carried), Self::Surfaces(absorbed)) => Self::Surfaces(
                carried
                    .merge(absorbed)
                    .map_err(|error| grana_base::fault::Fault::external(error.to_string()))?,
            ),
            (Self::Filaments(carried), Self::Filaments(absorbed)) => Self::Filaments(
                carried
                    .merge(absorbed)
                    .map_err(|error| grana_base::fault::Fault::external(error.to_string()))?,
            ),
            (Self::Cells(carried), Self::Cells(absorbed)) => Self::Cells(
                carried
                    .merge(absorbed)
                    .map_err(|error| grana_base::fault::Fault::external(error.to_string()))?,
            ),
            (Self::Spines(carried), Self::Spines(absorbed)) => Self::Spines(
                carried
                    .merge(absorbed)
                    .map_err(|error| grana_base::fault::Fault::external(error.to_string()))?,
            ),
            _ => return Err(grana_base::fault::Fault::FrameMergeKind),
        })
    }
}

#[cfg(test)]
mod tests {
    use grana_core::{
        Calibration, ChannelInfo, Extent, Intensity, Level, Pyramid, Spacing, Statistics,
        VoxelFormat,
    };
    use grana_measure::{Aggregate, Group};
    use grana_object::{
        SpineKind, SpineSet, SpineStatistics, grouped_tracks, spine_bounds, spine_mesh,
    };

    use super::*;
    use crate::{Dataset, Scene};

    #[test]
    fn spine_frames_track_and_aggregate_spine_measurements() {
        let level = Level::new(Extent::new(16, 16, 4), Spacing::new(1.0, 1.0, 1.0));
        let channel = ChannelInfo::new(
            "Channel 1",
            [1.0, 0.0, 0.0],
            Statistics::of(Intensity::new(0.0, 1.0), 2),
            VoxelFormat::U8,
        );
        let pyramid = Pyramid::new(
            vec![level],
            1,
            vec![channel],
            2,
            1.0,
            Calibration::Uncalibrated,
        );
        let mut scene = Scene::new(Dataset::synthetic("synthetic", pyramid));
        let filaments = scene.add_object(ObjectKind::Filaments, 0);
        let spines = scene
            .spined_object(filaments, "spines", Vec::new())
            .unwrap()
            .unwrap();
        let source = scene.objects.get(spines).unwrap().id_source();
        let mut nodes = Vec::new();
        for time in 0..2u32 {
            let base = [time as f32, 0.0, 0.0];
            let tip = [time as f32 + 0.8, 0.0, 0.0];
            let (vertices, indices) = spine_mesh(base, tip, 0.2, 0.4, 0);
            let (bounds, centroid) = spine_bounds(&vertices);
            let statistics =
                SpineStatistics::new(SpineKind::Mushroom, 0.8, 0.4, 0.2, centroid, bounds);
            let set = SpineSet::empty(0, 1)
                .appended(statistics, vertices, indices, None)
                .unwrap();
            let frame = ObjectFrame::Spines(set).committed(&source);
            let id = frame.ids().get(0).unwrap();
            nodes.push((0u32, time, id, centroid));
            scene.install(spines, time, frame).unwrap();
        }
        let tracks = grouped_tracks(1.0, nodes).unwrap();
        scene.install_tracks(spines, tracks).unwrap();
        let table = scene.table(spines, Group::Track, Aggregate::MEAN).unwrap();
        assert!(table.column("frames").is_some());
        let length = table.materialize(table.column("length_um_mean").unwrap());
        assert_eq!(length.len(), 1);
        assert!((length[0].present().unwrap() - 0.8).abs() < 1.0e-9);
        assert!(table.column("spine_type_mean").is_none());
    }
}
