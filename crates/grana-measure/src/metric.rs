use grana_object::{IntensityTable, SampleStatistics, SurfaceStatistics, TrackId, TrackSet};
use grana_volume::Stretch;

use crate::column::{Column, Unit, area_key, length_key, speed_key, volume_key};
use crate::table::Objects;

const FRACTIONAL_DECIMALS: u8 = 3;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Statistic {
    Mean,
    Sum,
    Minimum,
    Maximum,
    Deviation,
}

impl Statistic {
    pub const ALL: [Self; 5] = [
        Self::Mean,
        Self::Sum,
        Self::Minimum,
        Self::Maximum,
        Self::Deviation,
    ];

    pub fn index(self) -> u8 {
        match self {
            Self::Mean => 0,
            Self::Sum => 1,
            Self::Minimum => 2,
            Self::Maximum => 3,
            Self::Deviation => 4,
        }
    }

    pub fn from_index(index: u8) -> Option<Self> {
        Self::ALL.get(index as usize).copied()
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Mean => "mean",
            Self::Sum => "sum",
            Self::Minimum => "minimum",
            Self::Maximum => "maximum",
            Self::Deviation => "deviation",
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            Self::Mean => "mean",
            Self::Sum => "sum",
            Self::Minimum => "min",
            Self::Maximum => "max",
            Self::Deviation => "std",
        }
    }

    pub fn value(self, statistics: Option<SampleStatistics>) -> f32 {
        let Some(statistics) = statistics else {
            return f32::NAN;
        };
        match self {
            Self::Mean => statistics.mean(),
            Self::Sum => statistics.sum() as f32,
            Self::Minimum => statistics.minimum(),
            Self::Maximum => statistics.maximum(),
            Self::Deviation => statistics.deviation(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Measurement {
    Position(usize),
    Diameter,
    Contrast,
    Precision(usize),
    Volume,
    Area,
    Sphericity,
    MaxDiameter,
    HullVolume,
    Ellipsoid(usize),
    Voxels,
    Truncated,
    Length,
    Branches,
    Terminals,
    Junctions,
    Nodes,
    BranchDepth,
    Strahler,
    ShollPeakRadius,
    ShollPeakIntersections,
    NucleusVolume,
    NucleusArea,
    NucleusSphericity,
    CytoplasmVolume,
    NuclearRatio,
    Intensity {
        channel: usize,
        statistic: Statistic,
    },
}

impl Measurement {
    pub fn spots(channels: usize) -> Vec<Self> {
        Self::tail(
            channels,
            &[
                Self::Diameter,
                Self::Contrast,
                Self::Precision(0),
                Self::Precision(1),
                Self::Precision(2),
            ],
        )
    }

    pub fn surfaces(channels: usize) -> Vec<Self> {
        Self::tail(
            channels,
            &[
                Self::Volume,
                Self::Area,
                Self::Sphericity,
                Self::MaxDiameter,
                Self::HullVolume,
                Self::Ellipsoid(0),
                Self::Ellipsoid(1),
                Self::Ellipsoid(2),
                Self::Voxels,
                Self::Truncated,
            ],
        )
    }

    pub fn filaments(channels: usize) -> Vec<Self> {
        Self::tail(
            channels,
            &[
                Self::Length,
                Self::Diameter,
                Self::Volume,
                Self::Branches,
                Self::Terminals,
                Self::Junctions,
                Self::Nodes,
                Self::BranchDepth,
                Self::Strahler,
                Self::ShollPeakRadius,
                Self::ShollPeakIntersections,
            ],
        )
    }

    pub fn cells(channels: usize) -> Vec<Self> {
        Self::tail(
            channels,
            &[
                Self::Volume,
                Self::Area,
                Self::Sphericity,
                Self::MaxDiameter,
                Self::HullVolume,
                Self::Ellipsoid(0),
                Self::Ellipsoid(1),
                Self::Ellipsoid(2),
                Self::Voxels,
                Self::Truncated,
                Self::NucleusVolume,
                Self::NucleusArea,
                Self::NucleusSphericity,
                Self::CytoplasmVolume,
                Self::NuclearRatio,
            ],
        )
    }

    pub fn points(channels: usize) -> Vec<Self> {
        Self::tail(channels, &[])
    }

    pub fn label(self, channels: &[String]) -> String {
        match self {
            Self::Position(axis) => ["x", "y", "z"][axis].to_string(),
            Self::Diameter => "diameter".to_string(),
            Self::Contrast => "contrast".to_string(),
            Self::Precision(axis) => format!("precision {}", ["x", "y", "z"][axis]),
            Self::Volume => "volume".to_string(),
            Self::Area => "area".to_string(),
            Self::Sphericity => "sphericity".to_string(),
            Self::MaxDiameter => "max diameter".to_string(),
            Self::HullVolume => "convex hull volume".to_string(),
            Self::Ellipsoid(axis) => format!("ellipsoid axis {}", axis + 1),
            Self::Voxels => "voxels".to_string(),
            Self::Truncated => "truncated".to_string(),
            Self::Length => "length".to_string(),
            Self::Branches => "branches".to_string(),
            Self::Terminals => "terminals".to_string(),
            Self::Junctions => "junctions".to_string(),
            Self::Nodes => "nodes".to_string(),
            Self::BranchDepth => "branch depth".to_string(),
            Self::Strahler => "Strahler".to_string(),
            Self::ShollPeakRadius => "Sholl peak radius".to_string(),
            Self::ShollPeakIntersections => "Sholl peak intersections".to_string(),
            Self::NucleusVolume => "nucleus volume".to_string(),
            Self::NucleusArea => "nucleus area".to_string(),
            Self::NucleusSphericity => "nucleus sphericity".to_string(),
            Self::CytoplasmVolume => "cytoplasm volume".to_string(),
            Self::NuclearRatio => "nuclear ratio".to_string(),
            Self::Intensity { channel, statistic } => {
                format!("{} · {}", channels[channel], statistic.name())
            }
        }
    }

    pub fn key(self, keys: &[String]) -> String {
        match self {
            Self::Position(axis) => length_key(["x", "y", "z"][axis]),
            Self::Diameter => length_key("diameter"),
            Self::Contrast => "contrast".to_string(),
            Self::Precision(axis) => length_key(&format!("precision_{}", ["x", "y", "z"][axis])),
            Self::Volume => volume_key("volume"),
            Self::Area => area_key("area"),
            Self::Sphericity => "sphericity".to_string(),
            Self::MaxDiameter => length_key("max_diameter"),
            Self::HullVolume => volume_key("hull_volume"),
            Self::Ellipsoid(axis) => length_key(&format!("ellipsoid_axis_{}", axis + 1)),
            Self::Voxels => "voxels".to_string(),
            Self::Truncated => "truncated".to_string(),
            Self::Length => length_key("length"),
            Self::Branches => "branches".to_string(),
            Self::Terminals => "terminals".to_string(),
            Self::Junctions => "junctions".to_string(),
            Self::Nodes => "nodes".to_string(),
            Self::BranchDepth => "branch_depth".to_string(),
            Self::Strahler => "strahler".to_string(),
            Self::ShollPeakRadius => length_key("sholl_peak_radius"),
            Self::ShollPeakIntersections => "sholl_peak_intersections".to_string(),
            Self::NucleusVolume => volume_key("nucleus_volume"),
            Self::NucleusArea => area_key("nucleus_area"),
            Self::NucleusSphericity => "nucleus_sphericity".to_string(),
            Self::CytoplasmVolume => volume_key("cytoplasm_volume"),
            Self::NuclearRatio => "nuclear_ratio".to_string(),
            Self::Intensity { channel, statistic } => {
                format!("{}_intensity_{}", keys[channel], statistic.key())
            }
        }
    }

    pub fn unit(self) -> Unit {
        match self {
            Self::Position(_)
            | Self::Diameter
            | Self::Length
            | Self::MaxDiameter
            | Self::Ellipsoid(_)
            | Self::Precision(_)
            | Self::ShollPeakRadius => Unit::Micrometer,
            Self::Volume | Self::HullVolume | Self::NucleusVolume | Self::CytoplasmVolume => {
                Unit::CubicMicrometer
            }
            Self::Area | Self::NucleusArea => Unit::SquareMicrometer,
            Self::Contrast
            | Self::Sphericity
            | Self::NucleusSphericity
            | Self::NuclearRatio
            | Self::Voxels
            | Self::Truncated
            | Self::Branches
            | Self::Terminals
            | Self::Junctions
            | Self::Nodes
            | Self::BranchDepth
            | Self::Strahler
            | Self::ShollPeakIntersections
            | Self::Intensity { .. } => Unit::Count,
        }
    }

    pub fn decimals(self) -> u8 {
        match self {
            Self::Position(_) | Self::Diameter | Self::Length | Self::ShollPeakRadius => 3,
            Self::MaxDiameter | Self::Ellipsoid(_) | Self::HullVolume => 3,
            Self::Precision(_) => 4,
            Self::Contrast | Self::Sphericity | Self::NucleusSphericity => 4,
            Self::NuclearRatio => 3,
            Self::Volume | Self::Area | Self::NucleusVolume | Self::NucleusArea => 3,
            Self::CytoplasmVolume => 3,
            Self::Voxels
            | Self::Branches
            | Self::Terminals
            | Self::Junctions
            | Self::Nodes
            | Self::ShollPeakIntersections => 0,
            Self::BranchDepth | Self::Strahler => 0,
            Self::Truncated => 0,
            Self::Intensity { .. } => 2,
        }
    }

    pub fn aggregates(self) -> bool {
        !matches!(self, Self::Position(_))
    }

    pub fn colorable(self) -> bool {
        !matches!(self, Self::Position(_))
    }

    pub fn value(self, objects: Objects<'_>, object: usize, step: f32) -> f32 {
        assert!(
            step.is_finite() && step > 0.0,
            "a Sholl analysis steps a positive radius"
        );
        let intensities = objects.intensities();
        match objects {
            Objects::Spots(set) => {
                let spot = set.spots()[object];
                match self {
                    Self::Position(axis) => spot.center()[axis],
                    Self::Diameter => 2.0 * spot.equivalent_radius(),
                    Self::Contrast => spot.quality(),
                    Self::Precision(axis) => spot.sigma()[axis],
                    Self::Intensity { channel, statistic } => {
                        statistic.value(intensities.object(object, channel))
                    }
                    _ => self.unsupported("spots"),
                }
            }
            Objects::Surfaces(set) => {
                self.body(set.objects()[object], intensities, object, "surfaces")
            }
            Objects::Cells(set) => {
                let body = set.body(object);
                let nucleus = set.nucleus(object);
                match self {
                    Self::NucleusVolume => nucleus.volume() as f32,
                    Self::NucleusArea => nucleus.area() as f32,
                    Self::NucleusSphericity => nucleus.sphericity() as f32,
                    Self::CytoplasmVolume => (body.volume() - nucleus.volume()).max(0.0) as f32,
                    Self::NuclearRatio => (nucleus.volume() / body.volume()) as f32,
                    _ => self.body(body, intensities, object, "cells"),
                }
            }
            Objects::Filaments(set) => {
                let statistics = set.objects()[object];
                match self {
                    Self::Position(axis) => statistics.centroid()[axis],
                    Self::Length => statistics.length() as f32,
                    Self::Diameter => statistics.diameter() as f32,
                    Self::Volume => statistics.volume() as f32,
                    Self::Branches => statistics.branches() as f32,
                    Self::Terminals => statistics.terminals() as f32,
                    Self::Junctions => statistics.junctions() as f32,
                    Self::Nodes => statistics.nodes() as f32,
                    Self::BranchDepth | Self::Strahler => set.skeletons()[object]
                        .branching()
                        .map_or(f32::NAN, |branching| match self {
                            Self::Strahler => branching.strahler() as f32,
                            _ => branching.depth() as f32,
                        }),
                    Self::ShollPeakRadius | Self::ShollPeakIntersections => set.skeletons()[object]
                        .sholl(Stretch::UNITY, step)
                        .and_then(|sholl| sholl.peak())
                        .map_or(f32::NAN, |(radius, intersections)| match self {
                            Self::ShollPeakRadius => radius,
                            _ => intersections as f32,
                        }),
                    Self::Intensity { channel, statistic } => {
                        statistic.value(intensities.object(object, channel))
                    }
                    _ => self.unsupported("filaments"),
                }
            }
            Objects::Points(points) => match self {
                Self::Position(axis) => points.position(object)[axis],
                Self::Intensity { channel, statistic } => {
                    statistic.value(intensities.object(object, channel))
                }
                _ => self.unsupported("points"),
            },
        }
    }

    fn body(
        self,
        statistics: SurfaceStatistics,
        intensities: &IntensityTable,
        object: usize,
        kind: &str,
    ) -> f32 {
        match self {
            Self::Position(axis) => statistics.centroid()[axis],
            Self::Volume => statistics.volume() as f32,
            Self::Area => statistics.area() as f32,
            Self::Sphericity => statistics.sphericity() as f32,
            Self::MaxDiameter => statistics
                .shape()
                .map_or(f32::NAN, |shape| shape.diameter() as f32),
            Self::HullVolume => statistics
                .shape()
                .map_or(f32::NAN, |shape| shape.hull_volume() as f32),
            Self::Ellipsoid(axis) => statistics
                .shape()
                .map_or(f32::NAN, |shape| shape.axes()[axis] as f32),
            Self::Voxels => statistics.voxel_count() as f32,
            Self::Truncated => f32::from(u8::from(statistics.truncated())),
            Self::Intensity { channel, statistic } => {
                statistic.value(intensities.object(object, channel))
            }
            _ => self.unsupported(kind),
        }
    }

    fn unsupported(self, kind: &str) -> f32 {
        panic!("the measurement {self:?} is not measured on {kind}")
    }

    pub(crate) fn column(self, channels: &[String], keys: &[String]) -> Column {
        Column::new(
            self.label(channels),
            self.key(keys),
            self.unit(),
            self.decimals(),
        )
        .possibly_absent()
    }

    pub(crate) fn aggregate_column(
        self,
        channels: &[String],
        keys: &[String],
        aggregate: crate::table::Aggregate,
    ) -> Column {
        let decimals = if aggregate.fractional() {
            self.decimals().max(FRACTIONAL_DECIMALS)
        } else {
            self.decimals()
        };
        Column::new(
            self.label(channels),
            format!("{}_{}", self.key(keys), aggregate.key()),
            self.unit(),
            decimals,
        )
        .possibly_absent()
    }

    fn tail(channels: usize, measurements: &[Self]) -> Vec<Self> {
        let mut list = vec![Self::Position(0), Self::Position(1), Self::Position(2)];
        list.extend_from_slice(measurements);
        for channel in 0..channels {
            for statistic in Statistic::ALL {
                list.push(Self::Intensity { channel, statistic });
            }
        }
        list
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TrackMeasurement {
    Track,
    Parent,
    Daughters,
    First,
    Last,
    Nodes,
    Frames,
    Duration,
    Length,
    Displacement,
    Speed,
    Straightness,
    Confidence,
}

impl TrackMeasurement {
    pub const ALL: [Self; 13] = [
        Self::Track,
        Self::Parent,
        Self::Daughters,
        Self::First,
        Self::Last,
        Self::Nodes,
        Self::Frames,
        Self::Duration,
        Self::Length,
        Self::Displacement,
        Self::Speed,
        Self::Straightness,
        Self::Confidence,
    ];

    pub fn index(self) -> u8 {
        match self {
            Self::Track => 0,
            Self::Parent => 1,
            Self::Daughters => 2,
            Self::First => 3,
            Self::Last => 4,
            Self::Nodes => 5,
            Self::Frames => 6,
            Self::Duration => 7,
            Self::Length => 8,
            Self::Displacement => 9,
            Self::Speed => 10,
            Self::Straightness => 11,
            Self::Confidence => 12,
        }
    }

    pub fn from_index(index: u8) -> Option<Self> {
        Self::ALL.get(index as usize).copied()
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Track => "track",
            Self::Parent => "parent",
            Self::Daughters => "daughters",
            Self::First => "first frame",
            Self::Last => "last frame",
            Self::Nodes => "nodes",
            Self::Frames => "frames",
            Self::Duration => "duration",
            Self::Length => "length",
            Self::Displacement => "displacement",
            Self::Speed => "speed",
            Self::Straightness => "straightness",
            Self::Confidence => "confidence",
        }
    }

    pub fn column(self) -> Column {
        let (key, unit, decimals) = self.parts();
        Column::new(self.label(), key, unit, decimals)
    }

    pub fn unit(self) -> Unit {
        self.parts().1
    }

    pub fn decimals(self) -> u8 {
        self.parts().2
    }

    pub fn colorable(self) -> bool {
        !matches!(self, Self::Track | Self::Parent)
    }

    fn parts(self) -> (String, Unit, u8) {
        match self {
            Self::Track => ("track".to_string(), Unit::Count, 0),
            Self::Parent => ("parent".to_string(), Unit::Count, 0),
            Self::Daughters => ("daughters".to_string(), Unit::Count, 0),
            Self::First => ("first_frame".to_string(), Unit::Count, 0),
            Self::Last => ("last_frame".to_string(), Unit::Count, 0),
            Self::Nodes => ("nodes".to_string(), Unit::Count, 0),
            Self::Frames => ("frames".to_string(), Unit::Count, 0),
            Self::Duration => ("duration_s".to_string(), Unit::Second, 3),
            Self::Length => (length_key("length"), Unit::Micrometer, 3),
            Self::Displacement => (length_key("displacement"), Unit::Micrometer, 3),
            Self::Speed => (speed_key("speed"), Unit::MicrometerPerSecond, 4),
            Self::Straightness => ("straightness".to_string(), Unit::Count, 4),
            Self::Confidence => ("confidence".to_string(), Unit::Count, 3),
        }
    }

    pub fn value(self, track: TrackId, set: &TrackSet) -> f32 {
        let entry = set.track(track).expect("the track exists");
        let statistics = set.statistics(track).expect("the track has statistics");
        match self {
            Self::Track => track.raw() as f32,
            Self::Parent => set.parent(track).map_or(0.0, |parent| parent.raw() as f32),
            Self::Daughters => set.children(track).count() as f32,
            Self::First => (entry.start() + 1) as f32,
            Self::Last => (entry.end() + 1) as f32,
            Self::Nodes => entry.nodes().len() as f32,
            Self::Frames => statistics.frames() as f32,
            Self::Duration => statistics.duration() as f32,
            Self::Length => statistics.length() as f32,
            Self::Displacement => statistics.displacement() as f32,
            Self::Speed => statistics.speed().map_or(f32::NAN, |speed| speed as f32),
            Self::Straightness => statistics
                .straightness()
                .map_or(f32::NAN, |straightness| straightness as f32),
            Self::Confidence => set.confidence(track).map_or(f32::NAN, |value| value as f32),
        }
    }
}
