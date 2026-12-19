use std::time::{Duration, Instant};

use grana_editor::Panel;
use grana_project::ViewState;

use super::{AUTOSAVE_IDLE, AUTOSAVE_INTERVAL, App};
use crate::preference::Preference;
impl App {
    pub(super) fn sync_preference(&mut self) {
        let remote = &self.workspace.settings.remote;
        let preference = Preference {
            language: self.workspace.language,
            autosave: self.workspace.settings.autosave,
            budget: self.workspace.settings.budget(),
            check: self.update.automatic(),
            last: self.update.last(),
            unreadable: self.preference.unreadable,
            s3: grana_net::s3::Config {
                endpoint: remote.endpoint.trim().to_string(),
                region: remote.region.trim().to_string(),
                access_key: remote.access_key.trim().to_string(),
                secret_key: remote.secret_key.trim().to_string(),
                session_token: (!remote.session_token.trim().is_empty())
                    .then(|| remote.session_token.trim().to_string()),
            },
        };
        if preference == self.preference {
            return;
        }
        self.preference = preference;
        grana_net::s3::install(self.preference.s3.clone());
        if let Err(detail) = self.preference.save() {
            self.output = Some(detail);
        }
        self.request_redraw();
    }

    pub(super) fn sync_budget(&mut self) {
        let Some(surface) = self.surface.as_ref() else {
            return;
        };
        let limit = surface.budget();
        self.workspace.settings.budget_limit = limit;
        if self.applied_budget == Some(self.preference.budget) {
            return;
        }
        self.applied_budget = Some(self.preference.budget);
        if self.engine.is_none() {
            return;
        }
        if let Err(detail) = self.sync_dataset(true) {
            self.fail(detail);
        }
    }

    pub(super) fn sync_plate_panel(&mut self) {
        let identity = self
            .session
            .plate()
            .map(|view| (view.plate.name().to_string(), view.plate.len()));
        if identity == self.plate {
            return;
        }
        self.plate = identity;
        if self.plate.is_some() && self.workspace.panel.is_none() {
            self.workspace.panel = Some(Panel::Plate);
            self.workspace.last_panel = Panel::Plate;
            self.workspace.dock_height = self.workspace.dock_height.max(600.0);
        }
    }

    pub(super) fn view_state(&self) -> ViewState {
        ViewState {
            camera: self.panes.pane(0).camera().state(),
            timeline: self.session.timeline().clone(),
            export: self.session.export(),
        }
    }

    pub(super) fn apply_view(&mut self, view: &ViewState) {
        self.panes.primary_mut().camera_mut().restore(view.camera);
        self.session.restore_timeline(view.timeline.clone());
        self.workspace.playback.selected = None;
        self.workspace.playback.position = 0.0;
        self.panes.pane_mut(0).mark_fitted();
    }

    pub(super) fn dirty(&self) -> bool {
        self.session.dirty()
    }

    pub(super) fn track_changes(&mut self) {
        let revision = self.session.revision();
        if revision != self.revision {
            self.revision = revision;
            self.changed_at = Some(Instant::now());
        }
    }

    pub(super) fn autosave(&mut self) {
        if !self.workspace.settings.autosave
            || self.capture.is_some()
            || self.deferred.is_some()
            || self.workspace.prompt.is_some()
            || self.session.access().viewer()
        {
            return;
        }
        let now = Instant::now();
        let idle = self
            .changed_at
            .is_none_or(|at| now.duration_since(at) >= AUTOSAVE_IDLE);
        let due = self
            .autosave_at
            .is_none_or(|at| now.duration_since(at) >= AUTOSAVE_INTERVAL);
        if !idle || !due || !self.session.dirty() || self.session.analysing() {
            return;
        }
        if self.session.autosave(self.view_state()) {
            self.autosave_at = Some(now);
        }
    }

    pub(super) fn autosave_wait(&self) -> Duration {
        let held = self
            .autosave_at
            .map_or(Duration::ZERO, |at| Instant::now().duration_since(at));
        AUTOSAVE_INTERVAL.saturating_sub(held).max(AUTOSAVE_IDLE)
    }

    pub(super) fn sync_title(&mut self) {
        let name = self
            .session
            .document_name()
            .unwrap_or_else(|| grana_i18n::common::untitled(self.workspace.language).to_string());
        let title = if self.session.access().viewer() {
            format!(
                "Grana — {name} · {}",
                grana_i18n::app::viewer(self.workspace.language)
            )
        } else {
            let marker = if self.dirty() { " •" } else { "" };
            format!("Grana — {name}{marker}")
        };
        if self.title.as_deref() == Some(title.as_str()) {
            return;
        }
        self.title = Some(title.clone());
        if let Some(surface) = &self.surface {
            surface.window.set_title(&title);
        }
    }
}
