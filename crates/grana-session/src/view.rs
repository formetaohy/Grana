use grana_i18n::Language;
use grana_i18n::notice::Notice;
use grana_i18n::task::Label;
use std::collections::HashMap;
use std::path::PathBuf;

use grana_animation::Timeline;
use grana_image::{Plate, Series, Well};
use grana_project::{Export, NamedView};
use grana_scene::{Measure, ObjectSetId, Progress, Revision, Scene};

use crate::access::Access;
use crate::command::Action;
use crate::session::Localizations;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Error,
    Info,
}

#[derive(PartialEq)]
pub struct Message {
    notice: Notice,
    kind: Kind,
}

impl Message {
    pub fn error(notice: impl Into<Notice>) -> Self {
        Self {
            notice: notice.into(),
            kind: Kind::Error,
        }
    }

    pub fn info(notice: impl Into<Notice>) -> Self {
        Self {
            notice: notice.into(),
            kind: Kind::Info,
        }
    }

    pub fn text(&self, language: Language) -> String {
        self.notice.text(language)
    }

    pub fn kind(&self) -> Kind {
        self.kind
    }

    pub fn subject(&self) -> Option<&str> {
        self.notice.subject()
    }
}

pub struct BatchDataset {
    pub name: String,
    pub state: grana_i18n::batch::RowState,
    pub detail: grana_i18n::batch::RowDetail,
}

pub type BatchComparison = grana_pipeline::Comparison;

pub type BatchMetric = grana_pipeline::Metric;

pub type BatchSignificance = grana_pipeline::Significance;

pub type BatchInteraction = grana_pipeline::Interaction;

pub fn comparison_row(language: Language, row: &BatchComparison) -> String {
    grana_i18n::console::comparison_row(
        language,
        &row.group,
        &row.name,
        &grana_i18n::measure::column(language, &row.kind),
        row.objects,
        row.images,
    )
}

pub fn significance_test(language: Language, group: &str, test: &BatchSignificance) -> String {
    let effect = test
        .effect
        .map_or_else(|| "-".to_string(), |effect| format!("{effect:.2}"));
    let interval = test.interval_text().unwrap_or_else(|| "-".to_string());
    let experiment = grana_i18n::batch::test_groups(
        language,
        group,
        test.other(group),
        test.test.samples_a(),
        test.test.clusters_a(),
        &test.p_text(),
        &test.q_text(),
    );
    let rank = grana_i18n::batch::test_rank(
        language,
        &test.rank_p_text(),
        &test.rank_q_text(),
        &effect,
        test.rank.delta(),
        &interval,
        test.mark(),
    );
    format!("{experiment} · {rank}")
}

pub struct SweepSetView {
    pub key: String,
    pub name: String,
    pub parameters: Vec<(&'static str, f64)>,
}

pub struct BatchView<'a> {
    pub protocol: Option<&'a str>,
    pub datasets: &'a [BatchDataset],
    pub metrics: &'a [BatchMetric],
    pub comparison: &'a [BatchComparison],
    pub significance: &'a [BatchSignificance],
    pub interactions: &'a [BatchInteraction],
    pub output: Option<String>,
    pub jobs: usize,
    pub project: bool,
    pub channels: bool,
    pub running: bool,
    pub paused: bool,
    pub review: Option<usize>,
    pub review_ready: bool,
    pub message: Option<Notice>,
    pub sweep_sets: Vec<SweepSetView>,
    pub sweep: Vec<Option<String>>,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct StoreView {
    pub resident: u64,
    pub spilled: u64,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Network {
    pub fetched: u64,
    pub resumed: u64,
    pub rate: Option<f32>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Held {
    pub name: String,
    pub series: usize,
    pub project: Option<PathBuf>,
    pub savable: bool,
}

#[must_use]
pub enum Transfer {
    Started,
    Held(Vec<Held>),
    Refused,
}

pub struct IoView<'a> {
    pub loading: Option<&'a str>,
    pub document: Option<(Label, usize, usize)>,
    pub mesh: Option<MeshView<'a>>,
    pub message: Option<&'a Message>,
    pub failure: Option<&'a str>,
    pub name: Option<String>,
    pub dirty: bool,
    pub pending: usize,
    pub frames: u32,
    pub frame_interval: f32,
    pub exporting: Option<(u32, u32)>,
    pub export_message: Option<&'a str>,
    pub label: Option<(Label, usize, usize)>,
    pub store: StoreView,
    pub network: Option<Network>,
}

#[derive(Clone, Copy, Debug)]
pub struct MeshView<'a> {
    pub sets: &'a [ObjectSetId],
    pub done: usize,
    pub total: usize,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct HistoryView {
    pub undo: Option<Action>,
    pub redo: Option<Action>,
}

pub struct SeriesView<'a> {
    pub entries: &'a [Series],
    pub selected: usize,
}

#[derive(Clone, Copy)]
pub struct PlateView<'a> {
    pub plate: &'a Plate,
    pub selected: usize,
    pub thumbs: Option<&'a HashMap<usize, grana_raster::Bitmap>>,
    pub previews: usize,
}

impl<'a> PlateView<'a> {
    pub fn selected_well(&self) -> Option<&Well> {
        self.plate.well_of(self.selected)
    }

    pub fn thumbnail(&self, series: usize) -> Option<&'a grana_raster::Bitmap> {
        self.thumbs.and_then(|thumbs| thumbs.get(&series))
    }
}

pub struct RecoveryView<'a> {
    pub name: &'a str,
    pub detail: String,
    pub age: u64,
}

pub struct StitchView {
    pub folder: String,
    pub tiles: usize,
    pub channels: Vec<String>,
    pub channel: usize,
    pub series: usize,
    pub series_count: usize,
    pub rows: usize,
    pub columns: usize,
    pub running: bool,
    pub scanning: bool,
}

pub struct SessionView<'a> {
    pub access: Access,
    pub revision: Revision,
    pub scene: Option<&'a Scene>,
    pub measure: &'a Measure,
    pub measuring: bool,
    pub timeline: &'a Timeline,
    pub jobs: &'a [Progress],
    pub localizations: &'a Localizations,
    pub io: IoView<'a>,
    pub batch: Option<BatchView<'a>>,
    pub stitch: Option<StitchView>,
    pub history: HistoryView,
    pub series: SeriesView<'a>,
    pub plate: Option<PlateView<'a>>,
    pub labels: &'a [String],
    pub views: &'a [NamedView],
    pub recent: &'a [crate::RecentEntry],
    pub import: &'a [ImportNote],
    pub recovery: Option<RecoveryView<'a>>,
    pub export: Export,
}

pub use grana_format::ims::ImportedDiagnostic as ImportNote;

impl crate::Session {
    pub fn view<'a>(
        &'a self,
        export: Option<(u32, u32)>,
        export_message: Option<&'a str>,
        failure: Option<&'a str>,
    ) -> SessionView<'a> {
        SessionView {
            access: self.access(),
            revision: self.revision(),
            scene: self.scene(),
            measure: self.measure(),
            measuring: self.measuring(),
            timeline: self.timeline(),
            jobs: self.progress(),
            localizations: self.localizations(),
            io: self.io(export, export_message, failure),
            batch: self.batch(),
            stitch: self.stitch().map(|stitch| stitch.view()),
            history: self.history(),
            series: self.series(),
            plate: self.plate(),
            labels: self.label_images(),
            views: self.views(),
            recent: self.recent(),
            import: self.import(),
            recovery: self.recovery(),
            export: self.export(),
        }
    }
}
