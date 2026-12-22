use grana_analysis::localization::{Clusters, LocalizationReport};
use grana_core::Region;
use grana_measure::profile::DistanceProfile;
use grana_measure::{ColocSeries, ObjectColoc};
use grana_object::{RelationFrame, TrackSet};
use grana_optics::MeasuredPsf;
use grana_scene::{Alignment, Drift, ObjectFrame, ObjectSetId, Registration, Revision};

pub enum Event {
    Progress {
        time: u32,
        done: usize,
        total: usize,
    },
    Frame {
        time: u32,
        frame: ObjectFrame,
    },
    Cleared {
        time: u32,
    },
    Localization {
        pixel: f32,
        width: u32,
        height: u32,
        volume: bool,
        photons: bool,
        alignment: Alignment,
    },
    LocalizationReport {
        set: ObjectSetId,
        revision: Revision,
        report: Box<LocalizationReport>,
    },
    LocalizationClusters {
        set: ObjectSetId,
        revision: Revision,
        clusters: Box<Clusters>,
    },
    Tracks(TrackSet),
    Relation {
        time: u32,
        frame: RelationFrame,
    },
    Coloc {
        series: Box<ColocSeries>,
        region: Region,
    },
    ObjectColoc {
        coloc: Box<ObjectColoc>,
    },
    DistanceProfile {
        profile: Box<DistanceProfile>,
    },
    Drift(Drift),
    DriftSummary {
        segments: usize,
        fallback: usize,
    },
    Registration(Registration),
    Fiducial {
        channels: usize,
        pairs: usize,
        residual: f32,
    },
    Calibration {
        source: usize,
        psf: Box<MeasuredPsf>,
        beads: usize,
        iterations: u32,
    },
    Done,
    Failed(grana_base::fault::Fault),
}
