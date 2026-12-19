use grana_object::{
    IntensityTable, ObjectId, Polygon, SampleStatistics, SpineKind, SurfaceStatistics, TrackId,
    TrackSet,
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
    InstantSpeed,
    InstantAcceleration,
    StartDisplacement,
    TrackAge,
    Generation,
    RootTrack,
    DivisionFrame,
    CellCycle,
    Intensity {
        channel: usize,
        statistic: Statistic,
    },
}

impl Measurement {
    const TRACKED: [Self; 8] = [
        Self::InstantSpeed,
        Self::InstantAcceleration,
        Self::StartDisplacement,
        Self::TrackAge,
        Self::Generation,
        Self::RootTrack,
        Self::DivisionFrame,
        Self::CellCycle,
    ];

    fn tracked(mut list: Vec<Self>) -> Vec<Self> {
        list.extend(Self::TRACKED);
        list
    }

    pub fn spots(channels: usize) -> Vec<Self> {
        Self::tracked(Self::tail(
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
        ))
    }

    pub fn surfaces(channels: usize) -> Vec<Self> {
        Self::tracked(Self::tail(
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
        ))
    }

    pub fn filaments(channels: usize) -> Vec<Self> {
        Self::tracked(Self::tail(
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
        ))
    }

    pub fn spines(channels: usize) -> Vec<Self> {
        Self::tracked(Self::tail(
            channels,
            &[
                Self::Length,
                Self::SpineHeadDiameter,
                Self::SpineNeckDiameter,
                Self::SpineType,
            ],
        ))
    }

    pub fn cells(channels: usize) -> Vec<Self> {
        Self::tracked(Self::tail(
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
        ))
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
            Self::InstantSpeed => "instantaneous speed".to_string(),
            Self::InstantAcceleration => "instantaneous acceleration".to_string(),
            Self::StartDisplacement => "displacement from start".to_string(),
            Self::TrackAge => "track age".to_string(),
            Self::Generation => "generation".to_string(),
            Self::RootTrack => "root track".to_string(),
            Self::DivisionFrame => "division frame".to_string(),
            Self::CellCycle => "cell cycle".to_string(),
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
            Self::InstantSpeed => speed_key("instant_speed"),
            Self::InstantAcceleration => acceleration_key("instant_acceleration"),
            Self::StartDisplacement => length_key("start_displacement"),
            Self::TrackAge => "track_age_s".to_string(),
            Self::Generation => "generation".to_string(),
            Self::RootTrack => "root_track".to_string(),
            Self::DivisionFrame => "division_frame".to_string(),
            Self::CellCycle => "cell_cycle_s".to_string(),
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
            | Self::SpineNeckDiameter
            | Self::StartDisplacement => Unit::Micrometer,
            Self::InstantSpeed => Unit::MicrometerPerSecond,
            Self::InstantAcceleration => Unit::MicrometerPerSecondSquared,
            Self::TrackAge | Self::CellCycle => Unit::Second,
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
            | Self::Generation
            | Self::RootTrack
            | Self::DivisionFrame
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
            Self::InstantSpeed | Self::InstantAcceleration => 4,
            Self::StartDisplacement | Self::TrackAge | Self::CellCycle => 3,
            Self::Generation | Self::RootTrack | Self::DivisionFrame => 0,
            Self::Intensity { .. } => 2,
        }
    }

    pub fn aggregates(self) -> bool {
        !matches!(self, Self::Position(_) | Self::SpineType)
    }

    pub fn colorable(self) -> bool {
        !matches!(self, Self::Position(_))
    }

    pub fn is_tracked(self) -> bool {
        matches!(
            self,
            Self::InstantSpeed
                | Self::InstantAcceleration
                | Self::StartDisplacement
                | Self::TrackAge
                | Self::Generation
                | Self::RootTrack
                | Self::DivisionFrame
                | Self::CellCycle
        )
    }

    pub fn measure(
        self,
        objects: Objects<'_>,
        object: usize,
        step: f32,
        tracks: Option<&TrackSet>,
        time: u32,
        frame_interval: f32,
    ) -> f64 {
        if self.is_tracked() {
            self.track_value(tracks, time, frame_interval, objects.id(object))
                .unwrap_or(f64::NAN)
        } else {
            self.value(objects, object, step)
        }
    }

    pub fn track_value(
        self,
        tracks: Option<&TrackSet>,
        time: u32,
        frame_interval: f32,
        id: ObjectId,
    ) -> Option<f64> {
        assert!(
            self.is_tracked(),
            "a track measurement reads the track of its object"
        );
        assert!(
            frame_interval.is_finite() && frame_interval > 0.0,
            "a track measurement reads a positive frame interval"
        );
        let tracks = tracks?;
        let track_id = tracks.track_at(time, id)?;
        let track = tracks.track(track_id)?;
        let offset = usize::try_from(time.checked_sub(track.start())?).ok()?;
        let nodes = track.nodes();
        let node = nodes.get(offset)?;
        assert_eq!(
            node.id(),
            id,
            "a tracked object reads its node of the track"
        );
        let interval = f64::from(frame_interval);
        match self {
            Self::InstantSpeed => {
                let previous = nodes.get(offset.checked_sub(1)?)?;
                Some(distance(&previous.centroid(), &node.centroid()) / interval)
            }
            Self::InstantAcceleration => {
                let first = nodes.get(offset.checked_sub(2)?)?;
                let second = nodes.get(offset.checked_sub(1)?)?;
                let velocity = |from: [f32; 3], to: [f32; 3]| {
                    [0, 1, 2].map(|axis| (f64::from(to[axis]) - f64::from(from[axis])) / interval)
                };
                let previous = velocity(first.centroid(), second.centroid());
                let current = velocity(second.centroid(), node.centroid());
                let change = [0, 1, 2].map(|axis| current[axis] - previous[axis]);
                Some(norm(change) / interval)
            }
            Self::StartDisplacement => {
                let first = nodes.first()?;
                Some(distance(&first.centroid(), &node.centroid()))
            }
            Self::TrackAge => Some(f64::from(time - track.start()) * interval),
            Self::Generation => tracks.generation(track_id).map(f64::from),
            Self::RootTrack => tracks.root(track_id).map(|root| f64::from(root.raw())),
            Self::DivisionFrame => tracks.division_frame(track_id).map(f64::from),
            Self::CellCycle => tracks.cell_cycle(track_id),
            _ => None,
        }
    }

    pub fn value(self, objects: Objects<'_>, object: usize, step: f32) -> f64 {
        assert!(
            !self.is_tracked(),
            "a track measurement reads the track of its object"
        );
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

    pub fn column(self, channels: &[String], keys: &[String]) -> Column {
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

    pub fn aggregate_column(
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
            format!("{} · {}", self.label(channels), aggregate.name()),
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

fn distance(first: &[f32; 3], second: &[f32; 3]) -> f64 {
    norm([0, 1, 2].map(|axis| f64::from(second[axis]) - f64::from(first[axis])))
}

fn norm(vector: [f64; 3]) -> f64 {
    vector.iter().map(|value| value * value).sum::<f64>().sqrt()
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
