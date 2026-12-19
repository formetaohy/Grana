use super::*;

use grana_i18n::notice::Notice;
const FIELD_LIMIT: usize = 12;

pub(super) struct Field {
    pub(super) series: usize,
    pub(super) name: String,
    pub(super) source: Option<ProjectSource>,
    pub(super) fingerprint: Fingerprint,
    pub(super) document: Document,
    pub(super) localizations: Vec<grana_project::LocalizationRecord>,
    pub(super) unsaved: bool,
}

pub(super) enum Recovered {
    Field(Box<Field>),
    Changed { kept: bool },
    Absent,
}

#[derive(Default)]
pub(super) struct Fields {
    entries: Vec<Field>,
    stale: Vec<Field>,
}

impl Fields {
    pub(super) fn take(&mut self, series: usize, fingerprint: Fingerprint) -> Recovered {
        let Some(position) = self.entries.iter().position(|field| field.series == series) else {
            return Recovered::Absent;
        };
        let field = self.entries.remove(position);
        if field.fingerprint == fingerprint {
            return Recovered::Field(Box::new(field));
        }
        let kept = field.unsaved;
        if kept {
            self.stale.push(field);
        }
        Recovered::Changed { kept }
    }

    pub(super) fn keep(&mut self, field: Field) -> Result<(), Box<Field>> {
        self.entries.retain(|held| held.series != field.series);
        self.entries.push(field);
        while self.entries.len() > FIELD_LIMIT {
            let Some(position) = self.entries.iter().position(|held| !held.unsaved) else {
                let rejected = self
                    .entries
                    .pop()
                    .expect("the cache holds the entry it just accepted");
                return Err(Box::new(rejected));
            };
            self.entries.remove(position);
        }
        Ok(())
    }

    pub(super) fn clear(&mut self) {
        self.entries.clear();
        self.stale.clear();
    }

    pub(super) fn held(&self) -> Vec<Held> {
        self.entries
            .iter()
            .chain(self.stale.iter())
            .filter(|field| field.unsaved)
            .map(|field| Held {
                name: field.name.clone(),
                series: field.series,
                project: field.document.project.clone(),
                savable: field.source.is_some(),
            })
            .collect()
    }

    pub(super) fn find(&self, series: usize) -> Option<&Field> {
        self.entries
            .iter()
            .chain(self.stale.iter())
            .find(|field| field.series == series)
    }

    pub(super) fn find_mut(&mut self, series: usize) -> Option<&mut Field> {
        let Self { entries, stale } = self;
        entries
            .iter_mut()
            .find(|field| field.series == series)
            .or_else(|| stale.iter_mut().find(|field| field.series == series))
    }

    pub(super) fn remove(&mut self, series: usize) -> bool {
        let before = self.entries.len() + self.stale.len();
        self.entries.retain(|field| field.series != series);
        self.stale.retain(|field| field.series != series);
        self.entries.len() + self.stale.len() != before
    }

    pub(super) fn prune(&mut self) {
        self.stale.retain(|field| field.unsaved);
    }
}

impl Session {
    pub(super) fn capture_field(&mut self) -> Result<(), Held> {
        if self.loading.is_some() {
            return Ok(());
        }
        let unsaved = self.dirty();
        let Some(scene) = self.document.scene.take() else {
            return Ok(());
        };
        let fingerprint = self
            .fingerprint
            .take()
            .expect("a captured field names the dataset fingerprint it was opened with");
        let name = scene.dataset.name().to_string();
        let source = self.source_of(&scene.dataset, self.series_index);
        let view = self.document.current_view.take().map(|mut view| {
            view.timeline = self.document.animations.current().clone();
            view.export = self.document.export;
            view
        });
        self.document.view = view;
        let mut document = std::mem::take(&mut self.document);
        document.scene = Some(scene);
        let field = Field {
            series: self.series_index,
            name,
            source,
            fingerprint,
            document,
            localizations: self.localization.records(),
            unsaved,
        };
        match self.fields.keep(field) {
            Ok(()) => Ok(()),
            Err(field) => {
                self.recover_field(*field);
                let held = self
                    .fields
                    .held()
                    .into_iter()
                    .next()
                    .expect("a full cache holds analysis to release");
                Err(held)
            }
        }
    }

    pub(super) fn recover_field(&mut self, field: Field) {
        let Field {
            fingerprint,
            document,
            ..
        } = field;
        self.fingerprint = Some(fingerprint);
        self.document = document;
    }

    pub(super) fn switching_wells(&mut self) -> bool {
        if self.analysing() {
            self.notices
                .say(Message::error(Notice::WaitRunningAnalysisSwitchingWells));
            return true;
        }
        false
    }

    pub fn held(&self) -> Vec<Held> {
        self.fields.held()
    }

    pub fn save_field(&mut self, series: usize, path: PathBuf) -> bool {
        if self.access().viewer() {
            self.notices
                .say(Message::info(Notice::ViewerShowsRecordedAnalysisSave));
            return false;
        }
        if self.tasks.transferring() {
            self.notices
                .say(Message::error(Notice::WaitRunningTransferSavingAnother));
            return false;
        }
        let Some(field) = self.fields.find(series) else {
            self.notices
                .say(Message::error(Notice::NoWellCacheAnalysis(series)));
            return false;
        };
        let Some(source) = field.source.clone() else {
            self.notices
                .say(Message::error(Notice::DatasetFileOrRemoteSource));
            return false;
        };
        let scene = field
            .document
            .scene
            .as_ref()
            .expect("a cached field carries its scene");
        let project = Project::capture(
            scene,
            &field.document.measure,
            source,
            field_view(field),
            field.document.views.clone(),
            field.document.panes.clone(),
            field.fingerprint,
        )
        .with_animations(field.document.animations.clone())
        .with_figure(field.document.figure.clone())
        .with_localizations(field.localizations.clone());
        let hash = field.document.hash();
        self.tasks.document = Some(ProjectTransfer::save_field(project, path, hash, series));
        true
    }

    pub fn discard_field(&mut self, series: usize) -> bool {
        if self.fields.remove(series) {
            return true;
        }
        self.notices
            .say(Message::error(Notice::NoWellCacheAnalysis(series)));
        false
    }

    pub(super) fn admit(&mut self) -> Option<Transfer> {
        let held = self.fields.held();
        (!held.is_empty()).then_some(Transfer::Held(held))
    }
}

fn field_view(field: &Field) -> ViewState {
    match field.document.view.clone() {
        Some(view) => view,
        None => {
            let mut camera = grana_display::Camera::new(35.0);
            camera.fit(
                field
                    .document
                    .scene
                    .as_ref()
                    .expect("a cached field carries its scene")
                    .dataset
                    .world_size(),
                1.6,
            );
            ViewState {
                camera: camera.state(),
                timeline: field.document.animations.current().clone(),
                export: field.document.export,
            }
        }
    }
}
