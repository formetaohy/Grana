use grana_object::{
    IntensityTable, Polygon, SampleStatistics, SpineKind, SurfaceStatistics, TrackId, TrackSet,
};

use crate::column::{
    Column, Unit, acceleration_key, area_key, diffusion_key, length_key, speed_key, volume_key,
};
use crate::table::Objects;

const FRACTIONAL_DECIMALS: u8 = 3;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Statistic {
    Mean,
    Sum,
    Minimum,
    Maximum,
    Deviation,
    Median,
    LowerQuartile,
    UpperQuartile,
    Skewness,
    Kurtosis,
}

impl Statistic {
    pub const ALL: [Self; 10] = [
        Self::Mean,
        Self::Sum,
        Self::Minimum,
        Self::Maximum,
        Self::Deviation,
        Self::Median,
        Self::LowerQuartile,
        Self::UpperQuartile,
        Self::Skewness,
        Self::Kurtosis,
    ];

    pub fn index(self) -> u8 {
        match self {
            Self::Mean => 0,
            Self::Sum => 1,
            Self::Minimum => 2,
            Self::Maximum => 3,
            Self::Deviation => 4,
            Self::Median => 5,
            Self::LowerQuartile => 6,
            Self::UpperQuartile => 7,
            Self::Skewness => 8,
            Self::Kurtosis => 9,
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
            Self::Median => "median",
            Self::LowerQuartile => "lower quartile",
            Self::UpperQuartile => "upper quartile",
            Self::Skewness => "skewness",
            Self::Kurtosis => "kurtosis",
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            Self::Mean => "mean",
            Self::Sum => "sum",
            Self::Minimum => "min",
            Self::Maximum => "max",
            Self::Deviation => "std",
            Self::Median => "median",
            Self::LowerQuartile => "q1",
            Self::UpperQuartile => "q3",
            Self::Skewness => "skew",
            Self::Kurtosis => "kurtosis",
        }
    }

    pub fn value(self, statistics: Option<SampleStatistics>) -> f64 {
        let Some(statistics) = statistics else {
            return f64::NAN;
        };
        match self {
            Self::Mean => statistics.mean(),
            Self::Sum => statistics.sum(),
            Self::Minimum => statistics.minimum(),
            Self::Maximum => statistics.maximum(),
            Self::Deviation => statistics.deviation(),
            Self::Median => statistics.median().unwrap_or(f64::NAN),
            Self::LowerQuartile => statistics.lower_quartile().unwrap_or(f64::NAN),
            Self::UpperQuartile => statistics.upper_quartile().unwrap_or(f64::NAN),
            Self::Skewness => statistics.skewness().unwrap_or(f64::NAN),
            Self::Kurtosis => statistics.kurtosis().unwrap_or(f64::NAN),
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
    Perimeter,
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
    Spines,
    SpineDensity,
    SpineLength,
    SpineHeadDiameter,
    SpineNeckDiameter,
    SpineType,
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
                Self::Area,
                Self::Perimeter,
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
                Self::Spines,
                Self::SpineDensity,
                Self::SpineLength,
                Self::SpineHeadDiameter,
                Self::SpineNeckDiameter,
            ],
        )
    }

    pub fn spines(channels: usize) -> Vec<Self> {
        Self::tail(
            channels,
            &[
                Self::Length,
                Self::SpineHeadDiameter,
                Self::SpineNeckDiameter,
                Self::SpineType,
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
            Self::Perimeter => "perimeter".to_string(),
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
            Self::Spines => "spines".to_string(),
            Self::SpineDensity => "spine density".to_string(),
            Self::SpineLength => "spine length".to_string(),
            Self::SpineHeadDiameter => "spine head diameter".to_string(),
            Self::SpineNeckDiameter => "spine neck diameter".to_string(),
            Self::SpineType => "spine type".to_string(),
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
            Self::Perimeter => length_key("perimeter"),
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
            Self::Spines => "spines".to_string(),
            Self::SpineDensity => "spine_density_um_inv".to_string(),
            Self::SpineLength => length_key("spine_length"),
            Self::SpineHeadDiameter => length_key("spine_head_diameter"),
            Self::SpineNeckDiameter => length_key("spine_neck_diameter"),
            Self::SpineType => "spine_type".to_string(),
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
            | Self::Perimeter
            | Self::ShollPeakRadius
            | Self::SpineLength
            | Self::SpineHeadDiameter
            | Self::SpineNeckDiameter => Unit::Micrometer,
            Self::Volume | Self::HullVolume | Self::NucleusVolume | Self::CytoplasmVolume => {
                Unit::CubicMicrometer
            }
            Self::Area | Self::NucleusArea => Unit::SquareMicrometer,
            Self::SpineDensity => Unit::MicrometerInverse,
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
            | Self::Spines
            | Self::SpineType
            | Self::Intensity { .. } => Unit::Count,
        }
    }

    pub fn decimals(self) -> u8 {
        match self {
            Self::Position(_)
            | Self::Diameter
            | Self::Length
            | Self::ShollPeakRadius
            | Self::SpineLength
            | Self::SpineHeadDiameter
            | Self::SpineNeckDiameter => 3,
            Self::Perimeter | Self::MaxDiameter | Self::Ellipsoid(_) | Self::HullVolume => 3,
            Self::Precision(_) => 4,
            Self::Contrast | Self::Sphericity | Self::NucleusSphericity | Self::SpineDensity => 4,
            Self::NuclearRatio => 3,
            Self::Volume | Self::Area | Self::NucleusVolume | Self::NucleusArea => 3,
            Self::CytoplasmVolume => 3,
            Self::Voxels
            | Self::Branches
            | Self::Terminals
            | Self::Junctions
            | Self::Nodes
            | Self::ShollPeakIntersections
            | Self::Spines
            | Self::SpineType => 0,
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

    pub fn value(self, objects: Objects<'_>, object: usize, step: f32) -> f64 {
        assert!(
            step.is_finite() && step > 0.0,
            "a Sholl analysis steps a positive radius"
        );
        let intensities = objects.intensities();
        match objects {
            Objects::Spots(set) => {
                let spot = set.spots()[object];
                match self {
                    Self::Position(axis) => f64::from(spot.center()[axis]),
                    Self::Diameter => set.polygon(object).map_or_else(
                        || 2.0 * f64::from(spot.equivalent_radius()),
                        Polygon::diameter,
                    ),
                    Self::Area => set.polygon(object).map_or(f64::NAN, Polygon::area),
                    Self::Perimeter => set.polygon(object).map_or(f64::NAN, Polygon::perimeter),
                    Self::Contrast => f64::from(spot.quality()),
                    Self::Precision(axis) => f64::from(spot.sigma()[axis]),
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
                    Self::NucleusVolume => nucleus.volume(),
                    Self::NucleusArea => nucleus.area(),
                    Self::NucleusSphericity => nucleus.sphericity(),
                    Self::CytoplasmVolume => (body.volume() - nucleus.volume()).max(0.0),
                    Self::NuclearRatio => nucleus.volume() / body.volume(),
                    _ => self.body(body, intensities, object, "cells"),
                }
            }
            Objects::Filaments(set) => {
                let statistics = set.objects()[object];
                match self {
                    Self::Position(axis) => f64::from(statistics.centroid()[axis]),
                    Self::Length => statistics.length(),
                    Self::Diameter => statistics.diameter(),
                    Self::Volume => statistics.volume(),
                    Self::Branches => statistics.branches() as f64,
                    Self::Terminals => statistics.terminals() as f64,
                    Self::Junctions => statistics.junctions() as f64,
                    Self::Nodes => statistics.nodes() as f64,
                    Self::BranchDepth | Self::Strahler => set.skeletons()[object]
                        .branching()
                        .map_or(f64::NAN, |branching| match self {
                            Self::Strahler => branching.strahler() as f64,
                            _ => branching.depth() as f64,
                        }),
                    Self::ShollPeakRadius | Self::ShollPeakIntersections => set.skeletons()[object]
                        .sholl(step)
                        .and_then(|sholl| sholl.peak())
                        .map_or(f64::NAN, |(radius, intersections)| match self {
                            Self::ShollPeakRadius => f64::from(radius),
                            _ => intersections as f64,
                        }),
                    Self::Spines
                    | Self::SpineDensity
                    | Self::SpineLength
                    | Self::SpineHeadDiameter
                    | Self::SpineNeckDiameter => {
                        let analysis = set.skeletons()[object].spines();
                        match self {
                            Self::Spines => analysis
                                .as_ref()
                                .map_or(f64::NAN, |held| held.count() as f64),
                            Self::SpineDensity => {
                                analysis.as_ref().map_or(f64::NAN, |held| held.density())
                            }
                            Self::SpineLength => analysis
                                .as_ref()
                                .and_then(grana_object::SpineAnalysis::mean_length)
                                .unwrap_or(f64::NAN),
                            Self::SpineHeadDiameter => analysis
                                .as_ref()
                                .and_then(grana_object::SpineAnalysis::mean_head_diameter)
                                .map_or(f64::NAN, f64::from),
                            _ => analysis
                                .as_ref()
                                .and_then(grana_object::SpineAnalysis::mean_neck_diameter)
                                .map_or(f64::NAN, f64::from),
                        }
                    }
                    Self::Intensity { channel, statistic } => {
                        statistic.value(intensities.object(object, channel))
                    }
                    _ => self.unsupported("filaments"),
                }
            }
            Objects::Spines(set) => {
                let statistics = set.objects()[object];
                match self {
                    Self::Position(axis) => f64::from(statistics.centroid()[axis]),
                    Self::Length => statistics.length(),
                    Self::SpineHeadDiameter => f64::from(statistics.head_diameter()),
                    Self::SpineNeckDiameter => f64::from(statistics.neck_diameter()),
                    Self::SpineType => statistics.kind().index() as f64,
                    Self::Intensity { channel, statistic } => {
                        statistic.value(intensities.object(object, channel))
                    }
                    _ => self.unsupported("spines"),
                }
            }
            Objects::Points(points) => match self {
                Self::Position(axis) => f64::from(points.position(object)[axis]),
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
    ) -> f64 {
        match self {
            Self::Position(axis) => f64::from(statistics.centroid()[axis]),
            Self::Volume => statistics.volume(),
            Self::Area => statistics.area(),
            Self::Sphericity => statistics.sphericity(),
            Self::MaxDiameter => statistics
                .shape()
                .map_or(f64::NAN, |shape| shape.diameter()),
            Self::HullVolume => statistics
                .shape()
                .map_or(f64::NAN, |shape| shape.hull_volume()),
            Self::Ellipsoid(axis) => statistics
                .shape()
                .map_or(f64::NAN, |shape| shape.axes()[axis]),
            Self::Voxels => statistics.voxel_count() as f64,
            Self::Truncated => f64::from(u8::from(statistics.truncated())),
            Self::Intensity { channel, statistic } => {
                statistic.value(intensities.object(object, channel))
            }
            _ => self.unsupported(kind),
        }
    }

    fn unsupported(self, kind: &str) -> f64 {
        panic!("the measurement {self:?} is not measured on {kind}")
    }

    pub(crate) fn column(self, channels: &[String], keys: &[String]) -> Column {
        if self == Self::SpineType {
            return Column::categorical(
                self.label(channels),
                self.key(keys),
                SpineKind::ALL
                    .into_iter()
                    .map(|kind| kind.label().to_string())
                    .collect(),
            );
        }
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
    Diffusion,
    Anomalous,
    Gyration,
    PeakSpeed,
    Acceleration,
}

impl TrackMeasurement {
    pub const ALL: [Self; 18] = [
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
        Self::Diffusion,
        Self::Anomalous,
        Self::Gyration,
        Self::PeakSpeed,
        Self::Acceleration,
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
            Self::Diffusion => 13,
            Self::Anomalous => 14,
            Self::Gyration => 15,
            Self::PeakSpeed => 16,
            Self::Acceleration => 17,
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
            Self::Diffusion => "diffusion",
            Self::Anomalous => "anomalous exponent",
            Self::Gyration => "radius of gyration",
            Self::PeakSpeed => "peak speed",
            Self::Acceleration => "acceleration",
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
            Self::Diffusion => (
                diffusion_key("diffusion"),
                Unit::SquareMicrometerPerSecond,
                4,
            ),
            Self::Anomalous => ("anomalous".to_string(), Unit::Count, 3),
            Self::Gyration => (length_key("gyration"), Unit::Micrometer, 3),
            Self::PeakSpeed => (speed_key("peak_speed"), Unit::MicrometerPerSecond, 4),
            Self::Acceleration => (
                acceleration_key("acceleration"),
                Unit::MicrometerPerSecondSquared,
                4,
            ),
        }
    }

    pub fn value(self, track: TrackId, set: &TrackSet) -> f64 {
        let entry = set.track(track).expect("the track exists");
        let statistics = set.statistics(track).expect("the track has statistics");
        match self {
            Self::Track => track.raw() as f64,
            Self::Parent => set.parent(track).map_or(0.0, |parent| parent.raw() as f64),
            Self::Daughters => set.children(track).count() as f64,
            Self::First => (entry.start() + 1) as f64,
            Self::Last => (entry.end() + 1) as f64,
            Self::Nodes => entry.nodes().len() as f64,
            Self::Frames => statistics.frames() as f64,
            Self::Duration => statistics.duration(),
            Self::Length => statistics.length(),
            Self::Displacement => statistics.displacement(),
            Self::Speed => statistics.speed().unwrap_or(f64::NAN),
            Self::Straightness => statistics.straightness().unwrap_or(f64::NAN),
            Self::Confidence => set.confidence(track).unwrap_or(f64::NAN),
            Self::Diffusion => statistics.dynamics().diffusion().unwrap_or(f64::NAN),
            Self::Anomalous => statistics.dynamics().anomalous().unwrap_or(f64::NAN),
            Self::Gyration => statistics.dynamics().gyration(),
            Self::PeakSpeed => statistics.peak_speed().unwrap_or(f64::NAN),
            Self::Acceleration => statistics.acceleration().unwrap_or(f64::NAN),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{TrackMeasurement, TrackSet};
    use grana_object::{ObjectId, Track, TrackId, TrackNode};
    use grana_volume::Space;

    fn walk(frames: u32, step: f32) -> TrackSet {
        let nodes = (0..frames)
            .map(|frame| {
                let at = step * frame as f32;
                TrackNode::new(frame, ObjectId::new(frame + 1), [at, 0.0, 0.0])
            })
            .collect::<Vec<_>>();
        TrackSet::try_with_links(0.5, vec![Track::new(TrackId::new(1), nodes)], Vec::new())
            .expect("the walk forms a track set")
    }

    #[test]
    fn the_track_measurements_keep_their_stored_indices() {
        assert_eq!(TrackMeasurement::Track.index(), 0);
        assert_eq!(TrackMeasurement::Straightness.index(), 11);
        assert_eq!(TrackMeasurement::Confidence.index(), 12);
        assert_eq!(TrackMeasurement::Diffusion.index(), 13);
        assert_eq!(TrackMeasurement::Anomalous.index(), 14);
        assert_eq!(TrackMeasurement::Gyration.index(), 15);
        assert_eq!(TrackMeasurement::PeakSpeed.index(), 16);
        assert_eq!(TrackMeasurement::Acceleration.index(), 17);
        for measurement in TrackMeasurement::ALL {
            assert_eq!(
                TrackMeasurement::from_index(measurement.index()),
                Some(measurement)
            );
        }
    }

    #[test]
    fn a_single_step_track_has_no_acceleration() {
        let set = walk(2, 0.4);
        let track = TrackId::new(1);
        assert!(TrackMeasurement::Acceleration.value(track, &set).is_nan());
        assert!((TrackMeasurement::PeakSpeed.value(track, &set) - 0.8).abs() < 1.0e-5);
    }

    #[test]
    fn the_track_columns_name_their_dynamics() {
        let columns = TrackMeasurement::ALL
            .iter()
            .map(|measurement| measurement.column())
            .collect::<Vec<_>>();
        let keys = columns
            .iter()
            .map(|column| column.key())
            .collect::<Vec<_>>();
        assert!(keys.contains(&"diffusion_um2_s"), "{keys:?}");
        assert!(keys.contains(&"anomalous"), "{keys:?}");
        assert!(keys.contains(&"gyration_um"), "{keys:?}");
        assert!(keys.contains(&"peak_speed_um_s"), "{keys:?}");
        assert!(keys.contains(&"acceleration_um_s2"), "{keys:?}");
        assert_eq!(TrackMeasurement::ALL.len(), 18);
    }

    #[test]
    fn a_walk_reports_peak_speed_and_acceleration() {
        let set = walk(24, 0.4);
        let track = TrackId::new(1);
        let peak = TrackMeasurement::PeakSpeed.value(track, &set);
        assert!((peak - 0.8).abs() < 1.0e-5, "{peak}");
        let acceleration = TrackMeasurement::Acceleration.value(track, &set);
        assert!(acceleration.abs() < 1.0e-6, "{acceleration}");
        let turning = TrackSet::try_with_links(
            0.5,
            vec![Track::new(
                TrackId::new(2),
                vec![
                    TrackNode::new(0, ObjectId::new(1), [0.0, 0.0, 0.0]),
                    TrackNode::new(1, ObjectId::new(2), [1.0, 0.0, 0.0]),
                    TrackNode::new(2, ObjectId::new(3), [1.0, 1.0, 0.0]),
                ],
            )],
            Vec::new(),
        )
        .expect("the turn forms a track set");
        let turning_peak = TrackMeasurement::PeakSpeed.value(TrackId::new(2), &turning);
        let turning_acceleration = TrackMeasurement::Acceleration.value(TrackId::new(2), &turning);
        assert!((turning_peak - 2.0).abs() < 1.0e-5, "{turning_peak}");
        assert!(
            (turning_acceleration - 2.0_f64.sqrt() * 2.0 / 0.5).abs() < 1.0e-5,
            "{turning_acceleration}"
        );
    }

    #[test]
    fn a_directed_walk_holds_ballistic_columns() {
        let set = walk(24, 0.4);
        let track = TrackId::new(1);
        let anomalous = TrackMeasurement::Anomalous.value(track, &set);
        let diffusion = TrackMeasurement::Diffusion.value(track, &set);
        let gyration = TrackMeasurement::Gyration.value(track, &set);
        assert!((anomalous - 2.0).abs() < 1.0e-6, "{anomalous}");
        assert!(diffusion.is_finite() && diffusion > 0.0, "{diffusion}");
        let positions = set
            .track(track)
            .expect("the walk is tracked")
            .nodes()
            .iter()
            .map(|node| node.centroid()[0])
            .collect::<Vec<_>>();
        let mean = positions.iter().sum::<f32>() / positions.len() as f32;
        let reach = (positions
            .iter()
            .map(|at| f64::from(at - mean).powi(2))
            .sum::<f64>()
            / positions.len() as f64)
            .sqrt();
        assert!((gyration - reach).abs() < 1.0e-5, "{gyration} {reach}");
    }

    #[test]
    fn a_still_track_reports_an_absent_diffusion() {
        let set = walk(12, 0.0);
        let track = TrackId::new(1);
        assert!(TrackMeasurement::Diffusion.value(track, &set).is_nan());
        assert!(TrackMeasurement::Anomalous.value(track, &set).is_nan());
        assert_eq!(TrackMeasurement::Gyration.value(track, &set), 0.0);
        assert_eq!(TrackMeasurement::PeakSpeed.value(track, &set), 0.0);
        assert_eq!(TrackMeasurement::Acceleration.value(track, &set), 0.0);
    }

    #[test]
    fn a_voxel_space_rewrites_the_diffusion_column() {
        let column = TrackMeasurement::Diffusion.column().with_unit(Space::Voxel);
        assert_eq!(column.key(), "diffusion_um2_s");
        assert_eq!(column.header(), "diffusion_vx2_s");
        assert_eq!(column.unit().suffix(), "vx²/s");
    }
}
