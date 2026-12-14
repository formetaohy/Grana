use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::io::{self, Write};
use std::sync::Arc;

use grana_sync::RwLock;

use grana_object::{
    CellSet, FilamentSet, IntensityTable, ObjectId, ObjectIds, SpotSet, SurfaceSet, TrackId,
    TrackSet,
};

use crate::child::Child;
use crate::column::{Column, Unit, length_key};
use crate::csv;
use crate::filter::Filter;
use crate::frame::{Frame, FrameSource, Kind};
use crate::lasso::Lasso;
use crate::mask::Mask;
use crate::measured::Measured;
use crate::metric::{Measurement, TrackMeasurement};
use crate::points::Points;
use crate::relation::{RelationField, RelationRow};
use crate::sample::Sample;
use crate::spatial;
use grana_volume::Space;

pub(crate) fn neighbour_key() -> String {
    length_key("nearest_distance")
}

pub(crate) const NEIGHBOUR_LABEL: &str = "nearest neighbour";

pub type ColumnValues = Vec<(usize, Arc<Vec<Measured>>)>;

pub(crate) fn read(value: f64) -> Measured {
    if value.is_finite() {
        Measured::new(value, 1)
    } else {
        Measured::Absent
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Group {
    Object,
    Track,
    Timepoint,
    Molecule,
}

impl Group {
    pub const ALL: [Self; 4] = [Self::Object, Self::Track, Self::Timepoint, Self::Molecule];

    pub fn index(self) -> u8 {
        match self {
            Self::Object => 0,
            Self::Track => 1,
            Self::Timepoint => 2,
            Self::Molecule => 3,
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            Self::Object => "objects",
            Self::Track => "tracks",
            Self::Timepoint => "timepoints",
            Self::Molecule => "molecules",
        }
    }

    pub fn parse(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|group| group.key() == key)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Aggregate {
    kind: AggregateKind,
    percent: u8,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum AggregateKind {
    Mean,
    Sum,
    Minimum,
    Maximum,
    Deviation,
    Mad,
    Quantile,
}

impl Aggregate {
    pub const MEAN: Self = Self {
        kind: AggregateKind::Mean,
        percent: 0,
    };

    pub const SUM: Self = Self {
        kind: AggregateKind::Sum,
        percent: 0,
    };

    pub const MINIMUM: Self = Self {
        kind: AggregateKind::Minimum,
        percent: 0,
    };

    pub const MAXIMUM: Self = Self {
        kind: AggregateKind::Maximum,
        percent: 0,
    };

    pub const DEVIATION: Self = Self {
        kind: AggregateKind::Deviation,
        percent: 0,
    };

    pub const MAD: Self = Self {
        kind: AggregateKind::Mad,
        percent: 0,
    };

    pub(crate) const QUANTILES: [u8; 7] = [5, 10, 25, 50, 75, 90, 95];

    pub const ALL: [Self; 13] = [
        Self::MEAN,
        Self::SUM,
        Self::MINIMUM,
        Self::MAXIMUM,
        Self::DEVIATION,
        Self::MAD,
        Self::quantile_unchecked(5),
        Self::quantile_unchecked(10),
        Self::quantile_unchecked(25),
        Self::quantile_unchecked(50),
        Self::quantile_unchecked(75),
        Self::quantile_unchecked(90),
        Self::quantile_unchecked(95),
    ];

    const fn quantile_unchecked(percent: u8) -> Self {
        Self {
            kind: AggregateKind::Quantile,
            percent,
        }
    }

    pub fn quantile(percent: u8) -> Option<Self> {
        Self::QUANTILES
            .contains(&percent)
            .then_some(Self::quantile_unchecked(percent))
    }

    pub fn index(self) -> u8 {
        Self::ALL
            .iter()
            .position(|aggregate| *aggregate == self)
            .expect("an aggregate belongs to the catalog") as u8
    }

    pub fn from_index(index: u8) -> Option<Self> {
        Self::ALL.get(index as usize).copied()
    }

    pub fn name(self) -> &'static str {
        match self.kind {
            AggregateKind::Mean => "mean",
            AggregateKind::Sum => "sum",
            AggregateKind::Minimum => "minimum",
            AggregateKind::Maximum => "maximum",
            AggregateKind::Deviation => "deviation",
            AggregateKind::Mad => "MAD",
            AggregateKind::Quantile if self.percent == 50 => "median",
            AggregateKind::Quantile => "quantile",
        }
    }

    pub fn label(self) -> String {
        match self.kind {
            AggregateKind::Mean => "Mean".to_string(),
            AggregateKind::Sum => "Sum".to_string(),
            AggregateKind::Minimum => "Min".to_string(),
            AggregateKind::Maximum => "Max".to_string(),
            AggregateKind::Deviation => "SD (σ)".to_string(),
            AggregateKind::Mad => "MAD".to_string(),
            AggregateKind::Quantile if self.percent == 50 => "Median".to_string(),
            AggregateKind::Quantile => format!("P{}", self.percent),
        }
    }

    pub fn key(self) -> String {
        match self.kind {
            AggregateKind::Mean => "mean".to_string(),
            AggregateKind::Sum => "sum".to_string(),
            AggregateKind::Minimum => "min".to_string(),
            AggregateKind::Maximum => "max".to_string(),
            AggregateKind::Deviation => "std".to_string(),
            AggregateKind::Mad => "mad".to_string(),
            AggregateKind::Quantile if self.percent == 50 => "median".to_string(),
            AggregateKind::Quantile => format!("p{:02}", self.percent),
        }
    }

    pub(crate) fn fractional(self) -> bool {
        !matches!(
            self.kind,
            AggregateKind::Sum | AggregateKind::Minimum | AggregateKind::Maximum
        )
    }

    pub fn parse(key: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|aggregate| aggregate.key() == key)
    }

    pub fn apply(self, values: &[f64]) -> Measured {
        let collected = values
            .iter()
            .copied()
            .filter(|value| value.is_finite())
            .collect::<Vec<_>>();
        let Some(sample) = Sample::new(collected) else {
            return Measured::Absent;
        };
        let support =
            u32::try_from(sample.len()).expect("a sample count fits the support it reports");
        let value = match self.kind {
            AggregateKind::Mean => sample.mean(),
            AggregateKind::Sum => sample.mean() * sample.len() as f64,
            AggregateKind::Minimum => sample.minimum(),
            AggregateKind::Maximum => sample.maximum(),
            AggregateKind::Deviation => match sample.deviation() {
                Some(deviation) => deviation,
                None => return Measured::Absent,
            },
            AggregateKind::Mad => sample.mad(),
            AggregateKind::Quantile => sample.quantile(self.percent as f64),
        };
        Measured::new(value, support)
    }

    pub(crate) fn of_sample(self, sample: &Sample) -> Option<(f64, Option<(f64, f64)>)> {
        Some(match self.kind {
            AggregateKind::Mean => (sample.mean(), sample.mean_interval(0.95)),
            AggregateKind::Sum => (
                sample.mean() * sample.len() as f64,
                sample.mean_interval(0.95).map(|(lower, upper)| {
                    (lower * sample.len() as f64, upper * sample.len() as f64)
                }),
            ),
            AggregateKind::Quantile => (
                sample.quantile(self.percent as f64),
                sample.quantile_interval(self.percent as f64, 0.95),
            ),
            AggregateKind::Minimum => (sample.minimum(), None),
            AggregateKind::Maximum => (sample.maximum(), None),
            AggregateKind::Deviation => (sample.deviation()?, None),
            AggregateKind::Mad => (sample.mad(), None),
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Observation {
    time: u32,
    object: u32,
    track: u32,
    molecule: u32,
}

const ABSENT: u32 = u32::MAX;

impl Observation {
    fn new(
        time: Option<u32>,
        object: Option<ObjectId>,
        track: Option<TrackId>,
        molecule: Option<u32>,
    ) -> Self {
        Self {
            time: time.unwrap_or(ABSENT),
            object: object.map_or(0, ObjectId::raw),
            track: track.map_or(0, TrackId::raw),
            molecule: molecule.unwrap_or(ABSENT),
        }
    }

    pub fn time(self) -> Option<u32> {
        (self.time != ABSENT).then_some(self.time)
    }

    pub fn object(self) -> Option<ObjectId> {
        ObjectId::from_raw(self.object)
    }

    pub fn track(self) -> Option<TrackId> {
        TrackId::from_raw(self.track)
    }

    pub fn molecule(self) -> Option<u32> {
        (self.molecule != ABSENT).then_some(self.molecule)
    }
}

#[derive(Clone, Copy, Debug)]
pub enum Objects<'a> {
    Spots(&'a SpotSet),
    Surfaces(&'a SurfaceSet),
    Cells(&'a CellSet),
    Filaments(&'a FilamentSet),
    Points(&'a Points),
}

impl<'a> Objects<'a> {
    pub fn count(self) -> usize {
        match self {
            Self::Spots(set) => set.len(),
            Self::Surfaces(set) => set.object_count(),
            Self::Cells(set) => set.object_count(),
            Self::Filaments(set) => set.object_count(),
            Self::Points(points) => points.len(),
        }
    }

    pub fn channels(self) -> usize {
        self.intensities().channels()
    }

    pub fn spots(self) -> Option<&'a SpotSet> {
        match self {
            Self::Spots(set) => Some(set),
            Self::Surfaces(_) | Self::Cells(_) | Self::Filaments(_) | Self::Points(_) => None,
        }
    }

    pub fn molecule(self, object: usize) -> Option<u32> {
        match self {
            Self::Spots(set) => set.spots()[object].group(),
            Self::Surfaces(_) | Self::Cells(_) | Self::Filaments(_) | Self::Points(_) => None,
        }
    }

    pub fn id(self, object: usize) -> ObjectId {
        match self {
            Self::Spots(set) => set.id(object),
            Self::Surfaces(set) => set.id(object),
            Self::Cells(set) => set.id(object),
            Self::Filaments(set) => set.id(object),
            Self::Points(points) => points.ids().get(object),
        }
        .expect("every object of a frame carries its id")
    }

    pub fn ids(self) -> &'a ObjectIds {
        match self {
            Self::Spots(set) => set.ids(),
            Self::Surfaces(set) => set.ids(),
            Self::Cells(set) => set.ids(),
            Self::Filaments(set) => set.ids(),
            Self::Points(points) => points.ids(),
        }
    }

    pub(crate) fn intensities(self) -> &'a IntensityTable {
        match self {
            Self::Spots(set) => set.intensities(),
            Self::Surfaces(set) => set.intensities(),
            Self::Cells(set) => set.intensities(),
            Self::Filaments(set) => set.intensities(),
            Self::Points(points) => points.intensities(),
        }
    }
}

#[derive(Clone, Copy)]
enum ObjectCell {
    Frame,
    Time,
    Object,
    Track,
    Measure(Measurement),
    Relation { index: usize, field: RelationField },
    Child { index: usize, field: usize },
}

impl ObjectCell {
    fn column(
        &self,
        space: Space,
        channels: &[String],
        keys: &[String],
        relations: &[RelationRow<'_>],
        children: &[Child<'_>],
    ) -> Column {
        match self {
            Self::Frame => Column::new("frame", "frame", Unit::Count, 0),
            Self::Time => Column::new("time", "time_s", Unit::Second, 3),
            Self::Object => Column::new("object", "object", Unit::Count, 0),
            Self::Track => Column::new("track", "track", Unit::Count, 0),
            Self::Measure(measurement) => measurement.column(channels, keys).with_unit(space),
            Self::Relation { index, field } => {
                let row = relations[*index];
                field
                    .column(row.key(), row.target(), row.shift())
                    .with_unit(space)
            }
            Self::Child { index, field } => {
                let child = &children[*index];
                child.fields()[*field]
                    .column(child.key(), child.name(), channels, keys)
                    .with_unit(space)
            }
        }
    }

    fn value(
        &self,
        frame: &Frame<'_>,
        object: usize,
        tracks: Option<&TrackSet>,
        frame_interval: f32,
        step: f32,
    ) -> f64 {
        let id = frame.objects().id(object);
        match self {
            Self::Frame => f64::from(frame.time() + 1),
            Self::Time => f64::from(frame.time()) * f64::from(frame_interval),
            Self::Object => f64::from(id.raw()),
            Self::Track => tracks
                .and_then(|set| set.track_at(frame.time(), id))
                .map_or(0.0, |track| f64::from(track.raw())),
            Self::Measure(measurement) => measurement.value(frame.objects(), object, step),
            Self::Relation { index, field } => field.value(frame.relations()[*index], id),
            Self::Child { .. } => {
                panic!("a child cell reads its frame columns outside one object at a time")
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TimeField {
    Frame,
    Time,
    Objects,
}

impl TimeField {
    const ALL: [Self; 3] = [Self::Frame, Self::Time, Self::Objects];

    fn column(self) -> Column {
        match self {
            Self::Frame => Column::new("frame", "frame", Unit::Count, 0),
            Self::Time => Column::new("time", "time_s", Unit::Second, 3),
            Self::Objects => Column::new("objects", "objects", Unit::Count, 0),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum MoleculeField {
    Molecule,
    Localizations,
    First,
    Last,
}

impl MoleculeField {
    const ALL: [Self; 4] = [Self::Molecule, Self::Localizations, Self::First, Self::Last];

    fn column(self) -> Column {
        match self {
            Self::Molecule => Column::new("molecule", "molecule", Unit::Count, 0),
            Self::Localizations => Column::new("localizations", "localizations", Unit::Count, 0),
            Self::First => Column::new("first frame", "first_frame", Unit::Count, 0),
            Self::Last => Column::new("last frame", "last_frame", Unit::Count, 0),
        }
    }
}

#[derive(Clone)]
enum Plan {
    Object(ObjectCell),
    TrackIdentity(TrackMeasurement),
    TrackAggregate(Measurement),
    TrackRelation { index: usize, field: RelationField },
    TimeField(TimeField),
    TimeAggregate(Measurement),
    TimeRelation { index: usize, field: RelationField },
    MoleculeField(MoleculeField),
    MoleculePosition(usize),
    MoleculeSpread(usize),
    MoleculeAggregate(Measurement),
    MoleculeRelation { index: usize, field: RelationField },
    Neighbour { x: usize, y: usize, z: usize },
    BasisAggregate(usize),
    Explicit(Arc<Vec<Measured>>),
}

enum Lookup {
    Frames { bases: Vec<u32>, counts: Vec<u32> },
    Times(Vec<u32>),
    Tracks(HashMap<TrackId, u32>),
    Molecules(HashMap<u32, u32>),
}

impl Lookup {
    fn of(observations: &[Observation], group: Group, frames: u32) -> Self {
        match group {
            Group::Object => {
                let mut bases = Vec::<u32>::new();
                let mut counts = Vec::<u32>::new();
                for (row, observation) in observations.iter().enumerate() {
                    let Some(time) = observation.time() else {
                        continue;
                    };
                    let time = time as usize;
                    if bases.len() <= time {
                        bases.resize(time + 1, ABSENT);
                        counts.resize(time + 1, 0);
                    }
                    if bases[time] == ABSENT {
                        bases[time] = row as u32;
                    }
                    counts[time] += 1;
                }
                let frames = frames as usize;
                bases.resize(frames, ABSENT);
                counts.resize(frames, 0);
                Self::Frames { bases, counts }
            }
            Group::Timepoint => {
                let mut rows = Vec::<u32>::new();
                for (row, observation) in observations.iter().enumerate() {
                    let Some(time) = observation.time() else {
                        continue;
                    };
                    let time = time as usize;
                    if rows.len() <= time {
                        rows.resize(time + 1, ABSENT);
                    }
                    rows[time] = row as u32;
                }
                rows.resize(frames as usize, ABSENT);
                Self::Times(rows)
            }
            Group::Track => {
                let mut rows = HashMap::with_capacity(observations.len());
                for (row, observation) in observations.iter().enumerate() {
                    if let Some(track) = observation.track() {
                        rows.insert(track, row as u32);
                    }
                }
                Self::Tracks(rows)
            }
            Group::Molecule => {
                let mut rows = HashMap::with_capacity(observations.len());
                for (row, observation) in observations.iter().enumerate() {
                    if let Some(molecule) = observation.molecule() {
                        rows.insert(molecule, row as u32);
                    }
                }
                Self::Molecules(rows)
            }
        }
    }
}

struct Store {
    values: Vec<Option<Arc<Vec<Measured>>>>,
    extents: Vec<Option<(f64, f64)>>,
    pinned: Vec<bool>,
}

impl Store {
    fn align(&mut self, len: usize) {
        self.values.resize_with(len, || None);
        self.extents.resize_with(len, || None);
        self.pinned.resize(len, false);
    }

    fn reset(&mut self, len: usize) {
        self.values.clear();
        self.extents.clear();
        self.pinned.clear();
        self.align(len);
    }
}

pub struct PositionColumns {
    axes: [Arc<Vec<Measured>>; 3],
    rows: usize,
}

impl PositionColumns {
    pub fn at(&self, row: usize) -> Option<[f32; 3]> {
        assert!(row < self.rows, "the row lies inside the table");
        let mut position = [0.0f32; 3];
        for (slot, axis) in position.iter_mut().zip(&self.axes) {
            *slot = axis[row].present()? as f32;
        }
        Some(position)
    }
}

pub struct Table {
    columns: Vec<Column>,
    identity: usize,
    observations: Vec<Observation>,
    group: Group,
    aggregate: Aggregate,
    basis: Option<Arc<Table>>,
    sources: Vec<Option<usize>>,
    plan: Vec<Plan>,
    source: Arc<dyn FrameSource>,
    tracks: Option<Arc<TrackSet>>,
    frame_interval: f32,
    channels: usize,
    space: Space,
    step: f32,
    lookup: Lookup,
    molecules: Option<Arc<Vec<Molecule>>>,
    store: RwLock<Store>,
}

struct Draft {
    columns: Vec<Column>,
    identity: usize,
    observations: Vec<Observation>,
    group: Group,
    aggregate: Aggregate,
    plan: Vec<Plan>,
    sources: Vec<Option<usize>>,
    molecules: Option<Arc<Vec<Molecule>>>,
    basis: Option<Arc<Table>>,
    space: Space,
}

impl Draft {
    fn sealed(
        self,
        source: Arc<dyn FrameSource>,
        tracks: Option<Arc<TrackSet>>,
        frame_interval: f32,
    ) -> Table {
        let Self {
            columns,
            identity,
            observations,
            group,
            aggregate,
            plan,
            sources,
            molecules,
            basis,
            space,
        } = self;
        assert_eq!(
            plan.len(),
            columns.len(),
            "every column of a table holds its values"
        );
        assert_eq!(
            sources.len(),
            columns.len(),
            "every column of a table names its basis"
        );
        assert!(!columns.is_empty(), "a table has at least one column");
        assert!(identity < columns.len(), "a table keeps an identity column");
        let columns_count = columns.len();
        let lookup = Lookup::of(&observations, group, source.frames());
        let channels = source.channels().len();
        let step = source.step();
        let store = Store {
            values: vec![None; columns_count],
            extents: vec![None; columns_count],
            pinned: vec![false; columns_count],
        };
        Table {
            columns,
            identity,
            observations,
            group,
            aggregate,
            basis,
            sources,
            plan,
            source,
            tracks,
            frame_interval,
            channels,
            space,
            step,
            lookup,
            molecules,
            store: RwLock::new(store),
        }
    }
}

impl Table {
    pub fn build(
        source: Arc<dyn FrameSource>,
        tracks: Option<Arc<TrackSet>>,
        frame_interval: f32,
        group: Group,
        aggregate: Aggregate,
        basis: Option<Arc<Table>>,
    ) -> Self {
        assert!(
            !source.channels().is_empty(),
            "a table names at least one channel"
        );
        assert!(
            frame_interval.is_finite() && frame_interval > 0.0,
            "the frame interval is a positive duration"
        );
        let space = source.space();
        match group {
            Group::Object => {
                let mut table = object_table(Arc::clone(&source), tracks, frame_interval, space);
                table.attach_neighbours();
                table
            }
            Group::Track => {
                let basis = match basis {
                    Some(basis) => basis,
                    None => {
                        object_basis(Arc::clone(&source), tracks.clone(), frame_interval, space)
                    }
                };
                let mut table = track_table(
                    Arc::clone(&source),
                    tracks,
                    frame_interval,
                    aggregate,
                    space,
                );
                table.attach(basis);
                table
            }
            Group::Timepoint => {
                let basis = match basis {
                    Some(basis) => basis,
                    None => {
                        object_basis(Arc::clone(&source), tracks.clone(), frame_interval, space)
                    }
                };
                let mut table = timepoint_table(
                    Arc::clone(&source),
                    tracks,
                    frame_interval,
                    aggregate,
                    space,
                );
                table.attach(basis);
                table
            }
            Group::Molecule => {
                let mut table = molecule_table(
                    Arc::clone(&source),
                    tracks,
                    frame_interval,
                    aggregate,
                    space,
                );
                table.attach_neighbours();
                table
            }
        }
    }

    pub fn with_column(mut self, column: Column, values: Vec<Measured>) -> Self {
        assert_eq!(
            values.len(),
            self.rows(),
            "an appended column covers every observation"
        );
        self.append(column, Plan::Explicit(Arc::new(values)), None);
        self
    }

    fn append(&mut self, column: Column, plan: Plan, source: Option<usize>) {
        assert!(
            self.columns
                .iter()
                .all(|existing| existing.key() != column.key()),
            "a table names each column once"
        );
        assert_eq!(
            self.columns.len(),
            self.plan.len(),
            "a table keeps one plan per column"
        );
        self.columns.push(column);
        self.sources.push(source);
        self.plan.push(plan);
        self.write_store().align(self.columns.len());
    }

    fn read_store(&self) -> grana_sync::RwLockReadGuard<'_, Store> {
        let len = self.columns.len();
        self.store.read_or_reset(|store| {
            store.reset(len);
            grana_log::alert!("the measurement table cache was reset after a lock was poisoned");
        })
    }

    fn write_store(&self) -> grana_sync::RwLockWriteGuard<'_, Store> {
        let len = self.columns.len();
        self.store.write_or_reset(|store| {
            store.reset(len);
            grana_log::alert!("the measurement table cache was reset after a lock was poisoned");
        })
    }

    fn attach_neighbours(&mut self) {
        let (Some(x), Some(y), Some(z)) = (
            self.column(&length_key("x")),
            self.column(&length_key("y")),
            self.column(&length_key("z")),
        ) else {
            return;
        };
        let column = Column::new(NEIGHBOUR_LABEL, neighbour_key(), Unit::Micrometer, 3)
            .possibly_absent()
            .with_unit(self.space);
        self.append(column, Plan::Neighbour { x, y, z }, None);
    }

    fn attach(&mut self, basis: Arc<Table>) {
        self.sources = self
            .columns
            .iter()
            .map(|column| aggregated_source(&basis, column, self.aggregate))
            .collect();
        let key = neighbour_key();
        if let Some(source) = basis.column(&key) {
            let base = &basis.columns()[source];
            let column = aggregate_column(base, self.aggregate);
            self.append(column, Plan::BasisAggregate(source), Some(source));
        }
        self.basis = Some(basis);
    }

    pub fn materialize(&self, column: usize) -> Arc<Vec<Measured>> {
        assert!(
            column < self.columns.len(),
            "a column lies inside its table"
        );
        {
            let store = self.read_store();
            if let Some(values) = store.values[column].as_ref() {
                return Arc::clone(values);
            }
        }
        let values = self.compute(column);
        let mut store = self.write_store();
        if let Some(existing) = store.values[column].as_ref() {
            return Arc::clone(existing);
        }
        store.extents[column] = span(&values);
        store.values[column] = Some(Arc::clone(&values));
        values
    }

    pub fn materialize_many(&self, columns: &[usize]) {
        let missing = self.missing(columns);
        if missing.is_empty() {
            return;
        }
        let values = self.scan(&missing);
        self.install(values);
    }

    fn missing(&self, columns: &[usize]) -> Vec<usize> {
        let mut seen = vec![false; self.columns.len()];
        let mut missing = Vec::new();
        for column in columns {
            assert!(
                *column < self.columns.len(),
                "a column lies inside its table"
            );
            if std::mem::replace(&mut seen[*column], true) {
                continue;
            }
            if !self.cached(*column) {
                missing.push(*column);
            }
        }
        missing
    }

    pub fn scan(&self, columns: &[usize]) -> ColumnValues {
        let mut computed = vec![None; self.columns.len()];
        let mut objects = Vec::new();
        let mut aggregates = Vec::new();
        let mut singles = Vec::new();
        for &column in columns {
            assert!(
                column < self.columns.len(),
                "a column lies inside its table"
            );
            if computed[column].is_some() {
                continue;
            }
            match &self.plan[column] {
                Plan::Object(_) => objects.push(column),
                Plan::TrackAggregate(measurement) => {
                    aggregates.push((column, Value::Measurement(*measurement)))
                }
                Plan::TrackRelation { index, field } => aggregates.push((
                    column,
                    Value::Relation {
                        index: *index,
                        field: *field,
                    },
                )),
                Plan::TimeAggregate(measurement) => {
                    aggregates.push((column, Value::Measurement(*measurement)))
                }
                Plan::TimeRelation { index, field } => aggregates.push((
                    column,
                    Value::Relation {
                        index: *index,
                        field: *field,
                    },
                )),
                Plan::MoleculeAggregate(measurement) => {
                    aggregates.push((column, Value::Measurement(*measurement)))
                }
                Plan::MoleculeRelation { index, field } => aggregates.push((
                    column,
                    Value::Relation {
                        index: *index,
                        field: *field,
                    },
                )),
                _ => singles.push(column),
            }
        }
        if !objects.is_empty() {
            let values = self.object_block(&objects);
            for (column, values) in objects.into_iter().zip(values) {
                computed[column] = Some(Arc::new(values));
            }
        }
        if !aggregates.is_empty() {
            let values = match self.group {
                Group::Track => Some(self.track_block(&aggregates)),
                Group::Timepoint => Some(self.time_block(&aggregates)),
                Group::Molecule => Some(self.molecule_block(&aggregates)),
                Group::Object => None,
            };
            if let Some(values) = values {
                for ((column, _), values) in aggregates.into_iter().zip(values) {
                    computed[column] = Some(Arc::new(values));
                }
            } else {
                singles.extend(aggregates.into_iter().map(|(column, _)| column));
            }
        }
        for column in singles {
            if computed[column].is_none() {
                computed[column] = Some(self.compute(column));
            }
        }
        (0..self.columns.len())
            .filter_map(|column| computed[column].take().map(|values| (column, values)))
            .collect()
    }

    fn track_block(&self, entries: &[(usize, Value)]) -> Vec<Vec<Measured>> {
        let Some(tracks) = self.tracks.as_deref() else {
            return entries
                .iter()
                .map(|_| vec![Measured::ABSENT; self.rows()])
                .collect();
        };
        let mut collected = vec![vec![Vec::<f64>::new(); self.rows()]; entries.len()];
        self.source.visit_all(&mut |frame: Frame<'_>| {
            for object in 0..frame.objects().count() {
                let Some(track) = tracks.track_at(frame.time(), frame.objects().id(object)) else {
                    continue;
                };
                let Some(row) = self.row_of_track(track) else {
                    continue;
                };
                let row = row as usize;
                for (slot, (_, value)) in entries.iter().enumerate() {
                    collected[slot][row].push(value.of(&frame, object, self.step));
                }
            }
        });
        collected
            .into_iter()
            .map(|rows| self.aggregate_columns(rows))
            .collect()
    }

    fn time_block(&self, entries: &[(usize, Value)]) -> Vec<Vec<Measured>> {
        let mut rows = std::collections::HashMap::with_capacity(self.rows());
        for (row, observation) in self.observations.iter().enumerate() {
            if let Some(time) = observation.time() {
                rows.insert(time, row);
            }
        }
        let mut collected = vec![vec![Vec::<f64>::new(); self.rows()]; entries.len()];
        self.source.visit_all(&mut |frame: Frame<'_>| {
            let Some(&row) = rows.get(&frame.time()) else {
                return;
            };
            for (slot, (_, value)) in entries.iter().enumerate() {
                let values = &mut collected[slot][row];
                values.clear();
                for object in 0..frame.objects().count() {
                    values.push(value.of(&frame, object, self.step));
                }
            }
        });
        collected
            .into_iter()
            .map(|rows| {
                rows.iter()
                    .map(|values| self.aggregate.apply(values))
                    .collect()
            })
            .collect()
    }

    fn molecule_block(&self, entries: &[(usize, Value)]) -> Vec<Vec<Measured>> {
        let mut collected = vec![vec![Vec::<f64>::new(); self.rows()]; entries.len()];
        self.source.visit_all(&mut |frame: Frame<'_>| {
            let Some(spots) = frame.objects().spots() else {
                return;
            };
            for (object, spot) in spots.spots().iter().enumerate() {
                let Some(group) = spot.group() else {
                    continue;
                };
                let Some(row) = self.row_of_molecule(group) else {
                    continue;
                };
                let row = row as usize;
                for (slot, (_, value)) in entries.iter().enumerate() {
                    collected[slot][row].push(value.of(&frame, object, self.step));
                }
            }
        });
        collected
            .into_iter()
            .map(|rows| self.aggregate_columns(rows))
            .collect()
    }

    pub fn install(&self, values: ColumnValues) {
        for (column, values) in &values {
            assert!(
                *column < self.columns.len(),
                "a column lies inside its table"
            );
            assert_eq!(
                values.len(),
                self.rows(),
                "an installed column covers every observation"
            );
        }
        let mut store = self.write_store();
        for (column, values) in values {
            if store.values[column].is_some() {
                continue;
            }
            store.extents[column] = span(&values);
            store.values[column] = Some(values);
        }
    }

    pub fn cached_value(&self, row: usize, column: usize) -> Option<Measured> {
        assert!(
            row < self.rows() && column < self.columns.len(),
            "the cell lies inside the table"
        );
        let store = self.read_store();
        store.values[column].as_ref().map(|values| values[row])
    }

    pub fn cached_extent(&self, column: usize) -> Option<(f64, f64)> {
        assert!(column < self.columns.len(), "the column exists");
        self.read_store().extents[column]
    }

    pub fn retain(&self, columns: impl IntoIterator<Item = usize>) {
        let mut keep = vec![false; self.columns.len()];
        for column in columns {
            if let Some(slot) = keep.get_mut(column) {
                *slot = true;
            }
        }
        let mut store = self.write_store();
        for (index, pinned) in keep.iter().enumerate() {
            if *pinned || matches!(self.plan[index], Plan::Explicit(_)) {
                continue;
            }
            store.values[index] = None;
            store.extents[index] = None;
        }
        store.pinned = keep;
    }

    pub fn release(&self) {
        let mut store = self.write_store();
        for index in 0..self.columns.len() {
            if store.pinned[index] || matches!(self.plan[index], Plan::Explicit(_)) {
                continue;
            }
            store.values[index] = None;
            store.extents[index] = None;
        }
    }

    pub fn cached(&self, column: usize) -> bool {
        assert!(
            column < self.columns.len(),
            "a column lies inside its table"
        );
        self.read_store().values[column].is_some()
    }

    fn compute(&self, column: usize) -> Arc<Vec<Measured>> {
        match &self.plan[column] {
            Plan::Object(cell) => Arc::new(self.object_values(cell)),
            Plan::TrackIdentity(field) => Arc::new(self.track_identity_values(*field)),
            Plan::TrackAggregate(measurement) => {
                Arc::new(self.track_aggregate_values(*measurement))
            }
            Plan::TrackRelation { index, field } => {
                Arc::new(self.track_relation_values(*index, *field))
            }
            Plan::TimeField(field) => Arc::new(self.time_field_values(*field)),
            Plan::TimeAggregate(measurement) => Arc::new(self.time_aggregate_values(*measurement)),
            Plan::TimeRelation { index, field } => {
                Arc::new(self.time_relation_values(*index, *field))
            }
            Plan::MoleculeField(field) => Arc::new(self.molecule_field_values(*field)),
            Plan::MoleculePosition(axis) => Arc::new(self.molecule_position_values(*axis)),
            Plan::MoleculeSpread(axis) => Arc::new(self.molecule_spread_values(*axis)),
            Plan::MoleculeAggregate(measurement) => {
                Arc::new(self.molecule_aggregate_values(*measurement))
            }
            Plan::MoleculeRelation { index, field } => {
                Arc::new(self.molecule_relation_values(*index, *field))
            }
            Plan::Neighbour { x, y, z } => Arc::new(self.neighbour_values(*x, *y, *z)),
            Plan::BasisAggregate(column) => Arc::new(self.basis_aggregate_values(*column)),
            Plan::Explicit(values) => Arc::clone(values),
        }
    }

    fn object_values(&self, cell: &ObjectCell) -> Vec<Measured> {
        let mut values = vec![Measured::ABSENT; self.rows()];
        let mut row = 0usize;
        let tracks = self.tracks.as_deref();
        self.source.visit_all(&mut |frame: Frame<'_>| {
            assert_eq!(
                frame.objects().channels(),
                self.channels,
                "every frame measures every named channel"
            );
            let parents = frame.objects().count();
            if let ObjectCell::Child { index, field } = cell {
                let child = &frame.children()[*index];
                let columns = child.columns(&frame.objects());
                for value in columns[*field].iter().take(parents) {
                    values[row] = read(*value);
                    row += 1;
                }
                return;
            }
            for object in 0..parents {
                values[row] =
                    read(cell.value(&frame, object, tracks, self.frame_interval, self.step));
                row += 1;
            }
        });
        assert_eq!(
            row,
            values.len(),
            "the object rows follow the measured frames"
        );
        values
    }

    fn object_block(&self, columns: &[usize]) -> Vec<Vec<Measured>> {
        let mut values = columns
            .iter()
            .map(|_| vec![Measured::ABSENT; self.rows()])
            .collect::<Vec<_>>();
        let tracks = self.tracks.as_deref();
        let mut row = 0usize;
        self.source.visit_all(&mut |frame: Frame<'_>| {
            assert_eq!(
                frame.objects().channels(),
                self.channels,
                "every frame measures every named channel"
            );
            let parents = frame.objects().count();
            let mut children = BTreeMap::<usize, Vec<Vec<f64>>>::new();
            for column in columns {
                if let Plan::Object(ObjectCell::Child { index, .. }) = &self.plan[*column] {
                    children
                        .entry(*index)
                        .or_insert_with(|| frame.children()[*index].columns(&frame.objects()));
                }
            }
            for object in 0..parents {
                for (slot, column) in columns.iter().enumerate() {
                    values[slot][row] = match &self.plan[*column] {
                        Plan::Object(ObjectCell::Child { index, field }) => children[index][*field]
                            .get(object)
                            .map_or(Measured::ABSENT, |value| read(*value)),
                        Plan::Object(cell) => {
                            read(cell.value(&frame, object, tracks, self.frame_interval, self.step))
                        }
                        _ => unreachable!("an object block holds object columns"),
                    };
                }
                row += 1;
            }
        });
        assert_eq!(
            row,
            self.rows(),
            "the object rows follow the measured frames"
        );
        values
    }

    fn track_identity_values(&self, field: TrackMeasurement) -> Vec<Measured> {
        let Some(tracks) = self.tracks.as_deref() else {
            return vec![Measured::ABSENT; self.rows()];
        };
        self.observations
            .iter()
            .map(|observation| {
                observation
                    .track()
                    .filter(|track| tracks.track(*track).is_some())
                    .map_or(Measured::ABSENT, |track| read(field.value(track, tracks)))
            })
            .collect()
    }

    fn track_aggregate_values(&self, measurement: Measurement) -> Vec<Measured> {
        let Some(tracks) = self.tracks.as_deref() else {
            return vec![Measured::ABSENT; self.rows()];
        };
        let mut collected = vec![Vec::<f64>::new(); self.rows()];
        self.source.visit_all(&mut |frame: Frame<'_>| {
            for object in 0..frame.objects().count() {
                let Some(track) = tracks.track_at(frame.time(), frame.objects().id(object)) else {
                    continue;
                };
                let Some(row) = self.row_of_track(track) else {
                    continue;
                };
                collected[row as usize].push(measurement.value(frame.objects(), object, self.step));
            }
        });
        self.aggregate_columns(collected)
    }

    fn track_relation_values(&self, index: usize, field: RelationField) -> Vec<Measured> {
        let Some(tracks) = self.tracks.as_deref() else {
            return vec![Measured::ABSENT; self.rows()];
        };
        let mut collected = vec![Vec::<f64>::new(); self.rows()];
        self.source.visit_all(&mut |frame: Frame<'_>| {
            for object in 0..frame.objects().count() {
                let Some(track) = tracks.track_at(frame.time(), frame.objects().id(object)) else {
                    continue;
                };
                let Some(row) = self.row_of_track(track) else {
                    continue;
                };
                collected[row as usize]
                    .push(field.value(frame.relations()[index], frame.objects().id(object)));
            }
        });
        self.aggregate_columns(collected)
    }

    fn aggregate_columns(&self, collected: Vec<Vec<f64>>) -> Vec<Measured> {
        collected
            .iter()
            .map(|values| self.aggregate.apply(values))
            .collect()
    }

    fn time_field_values(&self, field: TimeField) -> Vec<Measured> {
        match field {
            TimeField::Frame => self
                .observations
                .iter()
                .map(|observation| {
                    observation.time().map_or(Measured::ABSENT, |time| {
                        Measured::new(f64::from(time + 1), 1)
                    })
                })
                .collect(),
            TimeField::Time => self
                .observations
                .iter()
                .map(|observation| {
                    observation.time().map_or(Measured::ABSENT, |time| {
                        Measured::new(f64::from(time) * f64::from(self.frame_interval), 1)
                    })
                })
                .collect(),
            TimeField::Objects => {
                let mut values = vec![Measured::ABSENT; self.rows()];
                self.source.visit_all(&mut |frame: Frame<'_>| {
                    if let Some(row) = self.row_of_time(frame.time()) {
                        values[row as usize] = Measured::new(frame.objects().count() as f64, 1);
                    }
                });
                values
            }
        }
    }

    fn time_aggregate_values(&self, measurement: Measurement) -> Vec<Measured> {
        let mut aggregated = BTreeMap::<u32, Measured>::new();
        self.source.visit_all(&mut |frame: Frame<'_>| {
            let mut collected = Vec::with_capacity(frame.objects().count());
            for object in 0..frame.objects().count() {
                collected.push(measurement.value(frame.objects(), object, self.step));
            }
            aggregated.insert(frame.time(), self.aggregate.apply(&collected));
        });
        self.observations
            .iter()
            .map(|observation| {
                observation
                    .time()
                    .and_then(|time| aggregated.get(&time))
                    .copied()
                    .unwrap_or(Measured::ABSENT)
            })
            .collect()
    }

    fn time_relation_values(&self, index: usize, field: RelationField) -> Vec<Measured> {
        let mut aggregated = BTreeMap::<u32, Measured>::new();
        self.source.visit_all(&mut |frame: Frame<'_>| {
            let mut collected = Vec::with_capacity(frame.objects().count());
            for object in 0..frame.objects().count() {
                collected.push(field.value(frame.relations()[index], frame.objects().id(object)));
            }
            aggregated.insert(frame.time(), self.aggregate.apply(&collected));
        });
        self.observations
            .iter()
            .map(|observation| {
                observation
                    .time()
                    .and_then(|time| aggregated.get(&time))
                    .copied()
                    .unwrap_or(Measured::ABSENT)
            })
            .collect()
    }

    fn molecule_field_values(&self, field: MoleculeField) -> Vec<Measured> {
        let molecules = self
            .molecules
            .as_deref()
            .expect("a molecule table keeps its localizations");
        molecules
            .iter()
            .map(|molecule| {
                Measured::new(
                    match field {
                        MoleculeField::Molecule => f64::from(molecule.group),
                        MoleculeField::Localizations => molecule.localizations as f64,
                        MoleculeField::First => f64::from(molecule.first + 1),
                        MoleculeField::Last => f64::from(molecule.last + 1),
                    },
                    1,
                )
            })
            .collect()
    }

    fn molecule_position_values(&self, axis: usize) -> Vec<Measured> {
        let molecules = self
            .molecules
            .as_deref()
            .expect("a molecule table keeps its localizations");
        molecules
            .iter()
            .map(|molecule| read(f64::from(molecule.centroid(axis))))
            .collect()
    }

    fn molecule_spread_values(&self, axis: usize) -> Vec<Measured> {
        let molecules = self
            .molecules
            .as_deref()
            .expect("a molecule table keeps its localizations");
        molecules
            .iter()
            .map(|molecule| read(f64::from(molecule.spread(axis))))
            .collect()
    }

    fn molecule_aggregate_values(&self, measurement: Measurement) -> Vec<Measured> {
        let mut collected = vec![Vec::<f64>::new(); self.rows()];
        self.source.visit_all(&mut |frame: Frame<'_>| {
            let Some(spots) = frame.objects().spots() else {
                return;
            };
            for (object, spot) in spots.spots().iter().enumerate() {
                let Some(group) = spot.group() else {
                    continue;
                };
                let Some(row) = self.row_of_molecule(group) else {
                    continue;
                };
                collected[row as usize].push(measurement.value(frame.objects(), object, self.step));
            }
        });
        self.aggregate_columns(collected)
    }

    fn molecule_relation_values(&self, index: usize, field: RelationField) -> Vec<Measured> {
        let mut collected = vec![Vec::<f64>::new(); self.rows()];
        self.source.visit_all(&mut |frame: Frame<'_>| {
            let Some(spots) = frame.objects().spots() else {
                return;
            };
            for (object, spot) in spots.spots().iter().enumerate() {
                let Some(group) = spot.group() else {
                    continue;
                };
                let Some(row) = self.row_of_molecule(group) else {
                    continue;
                };
                collected[row as usize]
                    .push(field.value(frame.relations()[index], frame.objects().id(object)));
            }
        });
        self.aggregate_columns(collected)
    }

    fn neighbour_values(&self, x: usize, y: usize, z: usize) -> Vec<Measured> {
        let xs = self.materialize(x);
        let ys = self.materialize(y);
        let zs = self.materialize(z);
        let mut values = vec![Measured::ABSENT; self.rows()];
        let mut frames = BTreeMap::<u32, Vec<(usize, [f32; 3])>>::new();
        for row in 0..self.rows() {
            let (Some(x), Some(y), Some(z)) =
                (xs[row].present(), ys[row].present(), zs[row].present())
            else {
                continue;
            };
            let Some(key) = self.bucket(self.observations[row]) else {
                continue;
            };
            frames
                .entry(key)
                .or_default()
                .push((row, [x as f32, y as f32, z as f32]));
        }
        for members in frames.into_values() {
            let points = members.iter().map(|(_, point)| *point).collect::<Vec<_>>();
            let distances = spatial::neighbour_distances(&points);
            for ((row, _), distance) in members.iter().zip(distances) {
                values[*row] = read(f64::from(distance));
            }
        }
        values
    }

    fn bucket(&self, observation: Observation) -> Option<u32> {
        match self.group {
            Group::Object => observation.time(),
            Group::Track => observation.track().map(TrackId::raw),
            Group::Timepoint => observation.time(),
            Group::Molecule => Some(0),
        }
    }

    fn basis_aggregate_values(&self, source: usize) -> Vec<Measured> {
        let Some(basis) = self.basis.as_deref() else {
            return vec![Measured::ABSENT; self.rows()];
        };
        let values = basis.materialize(source);
        let mut buckets = BTreeMap::<u32, Vec<f64>>::new();
        for row in 0..basis.rows() {
            let Some(value) = values[row].present() else {
                continue;
            };
            let Some(key) = self.key(basis.observation(row)) else {
                continue;
            };
            buckets.entry(key).or_default().push(value);
        }
        self.observations
            .iter()
            .map(|observation| {
                self.key(*observation)
                    .and_then(|key| buckets.get(&key))
                    .map_or(Measured::ABSENT, |values| self.aggregate.apply(values))
            })
            .collect()
    }

    fn key(&self, observation: Observation) -> Option<u32> {
        match self.group {
            Group::Object => None,
            Group::Track => observation.track().map(TrackId::raw),
            Group::Timepoint => observation.time(),
            Group::Molecule => observation.molecule(),
        }
    }

    pub(crate) fn group(&self) -> Group {
        self.group
    }

    pub(crate) fn aggregate(&self) -> Aggregate {
        self.aggregate
    }

    pub(crate) fn basis(&self) -> Option<&Table> {
        self.basis.as_deref()
    }

    pub fn basis_shared(&self) -> Option<Arc<Table>> {
        self.basis.clone()
    }

    pub fn columns(&self) -> &[Column] {
        &self.columns
    }

    pub fn column(&self, key: &str) -> Option<usize> {
        self.columns.iter().position(|column| column.key() == key)
    }

    pub fn identity_columns(&self) -> usize {
        self.identity
    }

    pub fn space(&self) -> Space {
        self.space
    }

    pub fn step(&self) -> f32 {
        self.step
    }

    pub fn rows(&self) -> usize {
        self.observations.len()
    }

    pub fn value(&self, row: usize, column: usize) -> Measured {
        assert!(
            row < self.rows() && column < self.columns.len(),
            "the cell lies inside the table"
        );
        self.materialize(column)[row]
    }

    pub fn observation(&self, row: usize) -> Observation {
        assert!(row < self.rows(), "the row lies inside the table");
        self.observations[row]
    }

    pub fn position_columns(&self) -> Option<PositionColumns> {
        let [x, y, z] = ["x", "y", "z"].map(|name| {
            let key = length_key(name);
            self.column(&key).map(|column| self.materialize(column))
        });
        Some(PositionColumns {
            axes: [x?, y?, z?],
            rows: self.rows(),
        })
    }

    pub fn molecule_rows(&self) -> Option<&HashMap<u32, u32>> {
        match &self.lookup {
            Lookup::Molecules(rows) => Some(rows),
            Lookup::Frames { .. } | Lookup::Times(_) | Lookup::Tracks(_) => None,
        }
    }

    pub(crate) fn row_of_time(&self, time: u32) -> Option<u32> {
        let row = match &self.lookup {
            Lookup::Times(rows) => rows.get(time as usize).copied(),
            Lookup::Frames { bases, .. } => bases.get(time as usize).copied(),
            Lookup::Tracks(_) | Lookup::Molecules(_) => None,
        }?;
        (row != ABSENT).then_some(row)
    }

    pub fn row_of_object(&self, time: u32, object: usize) -> Option<u32> {
        let Lookup::Frames { bases, counts } = &self.lookup else {
            return None;
        };
        let base = *bases.get(time as usize)?;
        let count = *counts.get(time as usize)?;
        if base == ABSENT || object >= count as usize {
            return None;
        }
        base.checked_add(u32::try_from(object).ok()?)
    }

    pub fn row_of_track(&self, track: TrackId) -> Option<u32> {
        let Lookup::Tracks(rows) = &self.lookup else {
            return None;
        };
        rows.get(&track).copied()
    }

    pub(crate) fn row_of_molecule(&self, molecule: u32) -> Option<u32> {
        let Lookup::Molecules(rows) = &self.lookup else {
            return None;
        };
        rows.get(&molecule).copied()
    }

    pub fn row(
        &self,
        time: Option<u32>,
        object: Option<usize>,
        track: Option<TrackId>,
        molecule: Option<u32>,
    ) -> Option<u32> {
        match self.group {
            Group::Object => self.row_of_object(time?, object?),
            Group::Track => self.row_of_track(track?),
            Group::Timepoint => self.row_of_time(time?),
            Group::Molecule => self.row_of_molecule(molecule?),
        }
    }

    pub(crate) fn gated_points(&self, gated: &Mask) -> Vec<(u32, Vec<[f32; 3]>)> {
        let basis = self.basis().unwrap_or(self);
        let (Some(x), Some(y), Some(z)) = (
            basis.column(&length_key("x")),
            basis.column(&length_key("y")),
            basis.column(&length_key("z")),
        ) else {
            return Vec::new();
        };
        let xs = basis.materialize(x);
        let ys = basis.materialize(y);
        let zs = basis.materialize(z);
        let explicit = self.basis().is_none();
        let frames = match self.group() {
            Group::Timepoint if !explicit => gated
                .iter()
                .filter_map(|row| self.observation(row).time())
                .collect::<BTreeSet<_>>(),
            _ => BTreeSet::new(),
        };
        let tracks = match self.group() {
            Group::Track if !explicit => gated
                .iter()
                .filter_map(|row| self.observation(row).track())
                .collect::<BTreeSet<_>>(),
            _ => BTreeSet::new(),
        };
        let mut slots = BTreeMap::<u32, Vec<[f32; 3]>>::new();
        for row in 0..basis.rows() {
            let admitted = if explicit {
                gated.contains(row)
            } else {
                match self.group() {
                    Group::Object => gated.contains(row),
                    Group::Timepoint => basis
                        .observation(row)
                        .time()
                        .is_some_and(|time| frames.contains(&time)),
                    Group::Track => basis
                        .observation(row)
                        .track()
                        .is_some_and(|track| tracks.contains(&track)),
                    Group::Molecule => gated.contains(row),
                }
            };
            if !admitted {
                continue;
            }
            let (Some(x), Some(y), Some(z)) =
                (xs[row].present(), ys[row].present(), zs[row].present())
            else {
                continue;
            };
            let Some(time) = basis.observation(row).time() else {
                continue;
            };
            slots
                .entry(time)
                .or_default()
                .push([x as f32, y as f32, z as f32]);
        }
        slots.into_iter().collect()
    }

    pub fn matching(
        &self,
        filters: &[Filter],
        lasso: Option<&Lasso>,
        frame: Option<u32>,
    ) -> Vec<u32> {
        let mut mask = self.frame_mask(frame);
        for filter in filters {
            mask.intersect(&self.filter_mask(*filter));
        }
        if let Some(lasso) = lasso {
            mask.intersect(&self.lasso_mask(lasso));
        }
        mask.to_rows()
    }

    pub fn frame_mask(&self, frame: Option<u32>) -> Mask {
        match frame {
            None => Mask::all(self.rows()),
            Some(frame) => Mask::of(self.rows(), |row| {
                self.observations[row].time() == Some(frame)
            }),
        }
    }

    pub fn filter_mask(&self, filter: Filter) -> Mask {
        assert!(
            filter.column() < self.columns.len(),
            "a filter names a column of its table"
        );
        let values = self.materialize(filter.column());
        Mask::of(self.rows(), |row| filter.admits(values[row]))
    }

    pub fn lasso_mask(&self, lasso: &Lasso) -> Mask {
        assert!(
            lasso.x() < self.columns.len() && lasso.y() < self.columns.len(),
            "a lasso names columns of its table"
        );
        let x = self.materialize(lasso.x());
        let y = self.materialize(lasso.y());
        Mask::of(self.rows(), |row| lasso.admits(x[row], y[row]))
    }

    pub fn count(&self, frame: Option<u32>) -> usize {
        match frame {
            None => self.rows(),
            Some(frame) => self
                .observations
                .iter()
                .filter(|observation| observation.time() == Some(frame))
                .count(),
        }
    }

    pub fn nearest(
        &self,
        rows: &[u32],
        axes: &[usize],
        target: &[f32],
        pixels: &[f32],
    ) -> Option<u32> {
        assert!(
            matches!(axes.len(), 1 | 2),
            "a probe names one or two plot axes"
        );
        assert_eq!(target.len(), axes.len(), "a probe targets every plot axis");
        assert_eq!(pixels.len(), axes.len(), "a probe measures every plot axis");
        assert!(
            target.iter().all(|value| value.is_finite()),
            "a probe targets finite values"
        );
        assert!(
            pixels
                .iter()
                .all(|value| value.is_finite() && *value >= 0.0),
            "a probe measures non-negative pixels"
        );
        let mut scales = Vec::with_capacity(axes.len());
        let mut values = Vec::with_capacity(axes.len());
        for (index, axis) in axes.iter().enumerate() {
            let (low, high) = self.extent(*axis)?;
            scales.push(if high > low {
                f64::from(pixels[index]) / (high - low)
            } else {
                0.0
            });
            values.push(self.materialize(*axis));
        }
        let mut nearest = None;
        let mut closest = f64::INFINITY;
        for row in rows {
            let row = *row as usize;
            let mut distance = 0.0;
            let mut present = true;
            for (index, _) in axes.iter().enumerate() {
                let Some(value) = values[index][row].present() else {
                    present = false;
                    break;
                };
                let delta = (value - f64::from(target[index])) * scales[index];
                distance += delta * delta;
            }
            if present && distance < closest {
                closest = distance;
                nearest = Some(row as u32);
            }
        }
        nearest
    }

    pub fn sort(&self, rows: &mut [u32], column: usize, descending: bool) {
        let values = self.materialize(column);
        rows.sort_by(|left, right| {
            let ordering = values[*left as usize].total_cmp(values[*right as usize]);
            if descending {
                ordering.reverse()
            } else {
                ordering
            }
        });
    }

    pub fn extent(&self, column: usize) -> Option<(f64, f64)> {
        assert!(column < self.columns.len(), "the column exists");
        self.materialize(column);
        self.read_store().extents[column]
    }

    pub fn write_csv(
        &self,
        writer: &mut impl Write,
        report: &mut dyn FnMut(usize, usize),
    ) -> io::Result<()> {
        let rows = (0..self.rows() as u32).collect::<Vec<_>>();
        self.write_csv_rows(writer, &rows, report)
    }

    pub fn write_csv_rows(
        &self,
        writer: &mut impl Write,
        rows: &[u32],
        report: &mut dyn FnMut(usize, usize),
    ) -> io::Result<()> {
        if !rows.is_empty() {
            self.materialize_many(&(0..self.columns.len()).collect::<Vec<_>>());
        }
        csv::write(
            writer,
            &self.columns,
            rows,
            |column| self.materialize(column),
            report,
        )
    }
}

#[derive(Clone, Copy)]
enum Value {
    Measurement(Measurement),
    Relation { index: usize, field: RelationField },
}

impl Value {
    fn of(self, frame: &Frame<'_>, object: usize, step: f32) -> f64 {
        match self {
            Self::Measurement(measurement) => measurement.value(frame.objects(), object, step),
            Self::Relation { index, field } => {
                field.value(frame.relations()[index], frame.objects().id(object))
            }
        }
    }
}

struct Molecule {
    group: u32,
    first: u32,
    last: u32,
    localizations: u32,
    sum: [f64; 3],
    square: [f64; 3],
}

impl Molecule {
    fn new(group: u32, time: u32) -> Self {
        Self {
            group,
            first: time,
            last: time,
            localizations: 0,
            sum: [0.0; 3],
            square: [0.0; 3],
        }
    }

    fn push(&mut self, time: u32, center: [f32; 3]) {
        self.last = time;
        self.localizations += 1;
        for (axis, value) in center.into_iter().enumerate() {
            let value = f64::from(value);
            self.sum[axis] += value;
            self.square[axis] += value * value;
        }
    }

    fn centroid(&self, axis: usize) -> f32 {
        (self.sum[axis] / f64::from(self.localizations)) as f32
    }

    fn spread(&self, axis: usize) -> f32 {
        if self.localizations < 2 {
            return f32::NAN;
        }
        let count = f64::from(self.localizations);
        let mean = self.sum[axis] / count;
        let variance = (self.square[axis] / count - mean * mean).max(0.0) * count / (count - 1.0);
        variance.sqrt() as f32
    }
}

fn object_table(
    source: Arc<dyn FrameSource>,
    tracks: Option<Arc<TrackSet>>,
    frame_interval: f32,
    space: Space,
) -> Table {
    let channels = source.channels();
    let keys = channel_keys(channels);
    let relations = source.relations();
    let children = source.children();
    let mut cells = vec![
        ObjectCell::Frame,
        ObjectCell::Time,
        ObjectCell::Object,
        ObjectCell::Track,
    ];
    cells.extend(
        source
            .kind()
            .measurements(channels.len())
            .into_iter()
            .map(ObjectCell::Measure),
    );
    for index in 0..relations.len() {
        for field in RelationField::ALL {
            cells.push(ObjectCell::Relation { index, field });
        }
    }
    for (index, child) in children.iter().enumerate() {
        for field in 0..child.fields().len() {
            cells.push(ObjectCell::Child { index, field });
        }
    }
    let columns = cells
        .iter()
        .map(|cell| cell.column(space, channels, &keys, &relations, &children))
        .collect::<Vec<_>>();
    let channel_count = channels.len();
    let mut observations = Vec::new();
    source.visit_all(&mut |frame: Frame<'_>| {
        assert_eq!(
            frame.objects().channels(),
            channel_count,
            "every frame measures every named channel"
        );
        let parents = frame.objects().count();
        for object in 0..parents {
            let id = frame.objects().id(object);
            let track = tracks
                .as_deref()
                .and_then(|set| set.track_at(frame.time(), id));
            observations.push(Observation::new(Some(frame.time()), Some(id), track, None));
        }
    });
    let plan = cells.iter().copied().map(Plan::Object).collect::<Vec<_>>();
    let sources = vec![None; plan.len()];
    Draft {
        columns,
        identity: 4,
        observations,
        group: Group::Object,
        aggregate: Aggregate::MEAN,
        plan,
        sources,
        molecules: None,
        basis: None,
        space,
    }
    .sealed(source, tracks, frame_interval)
}

fn object_basis(
    source: Arc<dyn FrameSource>,
    tracks: Option<Arc<TrackSet>>,
    frame_interval: f32,
    space: Space,
) -> Arc<Table> {
    let mut table = object_table(source, tracks, frame_interval, space);
    table.attach_neighbours();
    Arc::new(table)
}

fn track_table(
    source: Arc<dyn FrameSource>,
    tracks: Option<Arc<TrackSet>>,
    frame_interval: f32,
    aggregate: Aggregate,
    space: Space,
) -> Table {
    let channels = source.channels();
    let keys = channel_keys(channels);
    let relations = source.relations();
    let measurements = aggregated_measurements(source.kind(), channels.len());
    let fields = aggregated_relations(&relations);
    let mut columns = TrackMeasurement::ALL
        .iter()
        .map(|field| field.column().with_unit(space))
        .collect::<Vec<_>>();
    columns.extend(measurements.iter().map(|measurement| {
        measurement
            .aggregate_column(channels, &keys, aggregate)
            .with_unit(space)
    }));
    columns.extend(fields.iter().map(|(index, field)| {
        aggregate_relation_column(relations[*index], *field, aggregate, space)
    }));
    let mut plan = TrackMeasurement::ALL
        .iter()
        .map(|field| Plan::TrackIdentity(*field))
        .collect::<Vec<_>>();
    plan.extend(
        measurements
            .iter()
            .map(|measurement| Plan::TrackAggregate(*measurement)),
    );
    plan.extend(fields.iter().map(|(index, field)| Plan::TrackRelation {
        index: *index,
        field: *field,
    }));
    let observations = tracks.as_deref().map_or_else(Vec::new, |set| {
        set.tracks()
            .iter()
            .map(|track| Observation::new(None, None, Some(track.id()), None))
            .collect()
    });
    let sources = vec![None; plan.len()];
    Draft {
        columns,
        identity: TrackMeasurement::ALL.len(),
        observations,
        group: Group::Track,
        aggregate,
        plan,
        sources,
        molecules: None,
        basis: None,
        space,
    }
    .sealed(source, tracks, frame_interval)
}

fn timepoint_table(
    source: Arc<dyn FrameSource>,
    tracks: Option<Arc<TrackSet>>,
    frame_interval: f32,
    aggregate: Aggregate,
    space: Space,
) -> Table {
    let channels = source.channels();
    let keys = channel_keys(channels);
    let relations = source.relations();
    let measurements = aggregated_measurements(source.kind(), channels.len());
    let fields = aggregated_relations(&relations);
    let mut columns = TimeField::ALL
        .iter()
        .map(|field| field.column())
        .collect::<Vec<_>>();
    columns.extend(measurements.iter().map(|measurement| {
        measurement
            .aggregate_column(channels, &keys, aggregate)
            .with_unit(space)
    }));
    columns.extend(fields.iter().map(|(index, field)| {
        aggregate_relation_column(relations[*index], *field, aggregate, space)
    }));
    let mut plan = TimeField::ALL
        .iter()
        .map(|field| Plan::TimeField(*field))
        .collect::<Vec<_>>();
    plan.extend(
        measurements
            .iter()
            .map(|measurement| Plan::TimeAggregate(*measurement)),
    );
    plan.extend(fields.iter().map(|(index, field)| Plan::TimeRelation {
        index: *index,
        field: *field,
    }));
    let mut observations = Vec::new();
    source.visit_all(&mut |frame: Frame<'_>| {
        observations.push(Observation::new(Some(frame.time()), None, None, None));
    });
    let sources = vec![None; plan.len()];
    Draft {
        columns,
        identity: TimeField::ALL.len(),
        observations,
        group: Group::Timepoint,
        aggregate,
        plan,
        sources,
        molecules: None,
        basis: None,
        space,
    }
    .sealed(source, tracks, frame_interval)
}

fn molecule_table(
    source: Arc<dyn FrameSource>,
    tracks: Option<Arc<TrackSet>>,
    frame_interval: f32,
    aggregate: Aggregate,
    space: Space,
) -> Table {
    assert!(
        source.kind() == Kind::Spots,
        "a molecule table groups the localizations of a spot object set"
    );
    let channels = source.channels();
    let keys = channel_keys(channels);
    let relations = source.relations();
    let measurements = aggregated_measurements(source.kind(), channels.len());
    let fields = aggregated_relations(&relations);
    let mut columns = MoleculeField::ALL
        .iter()
        .map(|field| field.column())
        .collect::<Vec<_>>();
    columns.extend((0..3).map(|axis| position_column(axis).with_unit(space)));
    columns.extend((0..3).map(|axis| spread_column(axis).with_unit(space)));
    columns.extend(measurements.iter().map(|measurement| {
        measurement
            .aggregate_column(channels, &keys, aggregate)
            .with_unit(space)
    }));
    columns.extend(fields.iter().map(|(index, field)| {
        aggregate_relation_column(relations[*index], *field, aggregate, space)
    }));
    let mut molecules = Vec::<Molecule>::new();
    let mut index = HashMap::<u32, usize>::new();
    source.visit_all(&mut |frame: Frame<'_>| {
        let Some(set) = frame.objects().spots() else {
            return;
        };
        for spot in set.spots() {
            let Some(group) = spot.group() else {
                continue;
            };
            let row = *index.entry(group).or_insert_with(|| {
                molecules.push(Molecule::new(group, frame.time()));
                molecules.len() - 1
            });
            molecules[row].push(frame.time(), spot.center());
        }
    });
    let mut plan = MoleculeField::ALL
        .iter()
        .map(|field| Plan::MoleculeField(*field))
        .collect::<Vec<_>>();
    plan.extend((0..3).map(Plan::MoleculePosition));
    plan.extend((0..3).map(Plan::MoleculeSpread));
    plan.extend(
        measurements
            .iter()
            .map(|measurement| Plan::MoleculeAggregate(*measurement)),
    );
    plan.extend(fields.iter().map(|(index, field)| Plan::MoleculeRelation {
        index: *index,
        field: *field,
    }));
    let observations = molecules
        .iter()
        .map(|molecule| Observation::new(Some(molecule.first), None, None, Some(molecule.group)))
        .collect::<Vec<_>>();
    let sources = vec![None; plan.len()];
    Draft {
        columns,
        identity: MoleculeField::ALL.len() + 6,
        observations,
        group: Group::Molecule,
        aggregate,
        plan,
        sources,
        molecules: Some(Arc::new(molecules)),
        basis: None,
        space,
    }
    .sealed(source, tracks, frame_interval)
}

const AXES: [&str; 3] = ["x", "y", "z"];

fn position_column(axis: usize) -> Column {
    Column::new(AXES[axis], length_key(AXES[axis]), Unit::Micrometer, 3)
}

fn spread_column(axis: usize) -> Column {
    Column::new(
        format!("spread {}", AXES[axis]),
        length_key(&format!("spread_{}", AXES[axis])),
        Unit::Micrometer,
        4,
    )
    .possibly_absent()
}

fn aggregated_measurements(kind: Kind, channels: usize) -> Vec<Measurement> {
    kind.measurements(channels)
        .into_iter()
        .filter(|measurement| measurement.aggregates())
        .collect()
}

fn aggregated_relations(relations: &[RelationRow<'_>]) -> Vec<(usize, RelationField)> {
    let mut fields = Vec::with_capacity(relations.len() * RelationField::CONTINUOUS.len());
    for index in 0..relations.len() {
        for field in RelationField::CONTINUOUS {
            fields.push((index, field));
        }
    }
    fields
}

fn aggregate_relation_column(
    row: RelationRow<'_>,
    field: RelationField,
    aggregate: Aggregate,
    space: Space,
) -> Column {
    let base = field.column(row.key(), row.target(), row.shift());
    Column::new(
        base.label().to_string(),
        format!("{}_{}", base.key(), aggregate.key()),
        base.unit().in_space(space),
        base.decimals(),
    )
}

fn aggregate_column(base: &Column, aggregate: Aggregate) -> Column {
    Column::new(
        base.label().to_string(),
        format!("{}_{}", base.key(), aggregate.key()),
        base.unit(),
        base.decimals(),
    )
}

fn aggregated_source(basis: &Table, column: &Column, aggregate: Aggregate) -> Option<usize> {
    let suffix = format!("_{}", aggregate.key());
    let base = column.key().strip_suffix(&suffix)?;
    basis.column(base)
}

pub fn channel_keys(channels: &[String]) -> Vec<String> {
    let mut keys = Vec::with_capacity(channels.len());
    for (index, name) in channels.iter().enumerate() {
        let mut key = sanitize(name);
        if key.is_empty() {
            key = format!("channel{}", index + 1);
        }
        while keys.contains(&key) {
            key = format!("{key}_{}", index + 1);
        }
        keys.push(key);
    }
    keys
}

pub(crate) fn sanitize(name: &str) -> String {
    let key = name
        .chars()
        .map(|character| {
            if character.is_ascii_alphanumeric() {
                character.to_ascii_lowercase()
            } else {
                '_'
            }
        })
        .collect::<String>();
    key.trim_matches('_').to_string()
}

fn span(values: &[Measured]) -> Option<(f64, f64)> {
    values
        .iter()
        .filter_map(|value| value.present())
        .fold(None, |range, value| {
            Some(match range {
                None => (value, value),
                Some((minimum, maximum)) => (minimum.min(value), maximum.max(value)),
            })
        })
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use grana_object::{ObjectId, Track, TrackId, TrackNode, TrackSet};
    use grana_volume::Space;

    use super::{Aggregate, Frame, FrameSource, Kind, RelationRow, Table, track_table};
    use crate::child::Child;

    struct Walk {
        channels: Vec<String>,
    }

    impl FrameSource for Walk {
        fn frames(&self) -> u32 {
            1
        }

        fn kind(&self) -> Kind {
            Kind::Spots
        }

        fn channels(&self) -> &[String] {
            &self.channels
        }

        fn space(&self) -> Space {
            Space::Physical
        }

        fn step(&self) -> f32 {
            0.5
        }

        fn relations(&self) -> Vec<RelationRow<'_>> {
            Vec::new()
        }

        fn children(&self) -> Vec<Child<'_>> {
            Vec::new()
        }

        fn visit(&self, _time: u32, _visit: &mut dyn FnMut(Frame<'_>)) {}
    }

    fn walk_set() -> Arc<TrackSet> {
        let nodes = (0..24)
            .map(|frame| {
                TrackNode::new(
                    frame,
                    ObjectId::new(frame + 1),
                    [0.4 * frame as f32, 0.0, 0.0],
                )
            })
            .collect::<Vec<_>>();
        Arc::new(
            TrackSet::try_with_links(0.5, vec![Track::new(TrackId::new(1), nodes)], Vec::new())
                .expect("the walk forms a track set"),
        )
    }

    #[test]
    fn a_track_table_carries_the_dynamics_of_each_track() {
        let source: Arc<dyn FrameSource> = Arc::new(Walk {
            channels: Vec::new(),
        });
        let table: Table = track_table(
            source,
            Some(walk_set()),
            0.5,
            Aggregate::MEAN,
            Space::Physical,
        );
        let diffusion = table
            .column("diffusion_um2_s")
            .expect("the table carries the diffusion column");
        let anomalous = table
            .column("anomalous")
            .expect("the table carries the anomalous exponent column");
        assert_eq!(table.rows(), 1);
        let slope = table
            .value(0, anomalous)
            .present()
            .expect("the walk holds a slope");
        assert!((slope - 2.0).abs() < 1.0e-5, "{slope}");
        assert!(
            table
                .value(0, diffusion)
                .present()
                .expect("the walk holds a diffusion")
                > 0.0
        );
    }
}