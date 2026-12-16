use std::path::PathBuf;

use grana_session::{Command, Effect, Held, Inquiry, Transfer};

use super::{App, Resume};

impl App {
    pub(super) fn apply(&mut self, commands: Vec<Command>) -> bool {
        if commands.is_empty() {
            self.validate_mask();
            return false;
        }
        let view = self.view_state();
        self.session.observe_view(view);
        for command in commands {
            if command.replaces_document()
                && !self.release_document(Resume::Command(command.clone()))
            {
                return false;
            }
            if self.execute(command) {
                return true;
            }
            if self.session.inquiry_pending() {
                self.poll_inquiry();
                return true;
            }
        }
        self.validate_mask();
        false
    }

    pub(super) fn execute(&mut self, command: Command) -> bool {
        if matches!(command, Command::SetTime(_) | Command::ClearKeyframes) {
            self.workspace.playback.pause();
        }
        match self.session.execute(command) {
            Effect::None => {}
            Effect::Repaint => self.request_redraw(),
            Effect::Held { fields, retry } => {
                self.begin_fields(fields, Resume::Command(*retry));
                self.request_redraw();
                return true;
            }
            Effect::OpenAny => self.ask_any(),
            Effect::OpenDataset => self.ask_dataset(),
            Effect::OpenImage => self.ask_image(),
            Effect::OpenTiles => self.ask_tiles(),
            Effect::OpenProject => self.ask_project(),
            Effect::OpenPackage => self.ask_package(),
            Effect::SaveProject { choose } => self.ask_project_path(choose, |app, path| {
                let Some(path) = path else {
                    return;
                };
                let view = app.view_state();
                app.session.save_project(path, view);
            }),
            Effect::Snapshot => self.begin_snapshot(),
            Effect::Figure => self.begin_figure(),
            Effect::Chart => self.begin_chart(),
            Effect::Comparison => self.begin_comparison(),
            Effect::Lineage => self.begin_lineage(),
            Effect::Movie { transparent } => self.begin_movie(transparent),
            Effect::Sequence => self.begin_sequence(),
            Effect::CancelExport => self.cancel_export(),
            Effect::Keyframe => self.set_keyframe(),
        }
        !self.awaiting.is_empty()
    }

    fn absorb(&mut self, transfer: Transfer) {
        if let Transfer::Held(held) = transfer {
            self.report_held(held);
        }
    }

    fn report_held(&mut self, held: Vec<Held>) {
        let names = held
            .iter()
            .map(|field| field.name.as_str())
            .collect::<Vec<_>>()
            .join(", ");
        self.output = Some(format!(
            "save or discard the unsaved analysis of {names} before opening another document"
        ));
        self.request_redraw();
    }

    pub(super) fn validate_mask(&mut self) {
        let Some(brush) = self.workspace.tool.mask() else {
            return;
        };
        let held = self
            .session
            .scene()
            .is_some_and(|scene| scene.objects.get(brush.set).is_some());
        if !held {
            self.workspace.tool = grana_editor::Tool::Navigate;
            self.mask_path.clear();
        }
    }

    fn ask_any(&mut self) {
        let language = self.workspace.language;
        let images = grana_image::extensions();
        let mut supported = images.clone();
        supported.push(grana_session::PROJECT_EXTENSION);
        self.ask(
            Inquiry::choose(grana_i18n::app::open_anything(language))
                .filter(grana_i18n::app::supported_files(language), &supported)
                .filter(
                    grana_i18n::app::grana_project(language),
                    &[grana_session::PROJECT_EXTENSION],
                )
                .filter(grana_i18n::app::microscopy_image(language), &images),
            |app, path| {
                if let Some(path) = path {
                    let transfer = app.session.open_path(path);
                    app.absorb(transfer);
                }
            },
        );
    }

    fn ask_dataset(&mut self) {
        self.ask(
            Inquiry::folder(grana_i18n::app::open_folder(self.workspace.language)),
            |app, path| {
                if let Some(path) = path {
                    let transfer = app.session.open_path(path);
                    app.absorb(transfer);
                }
            },
        );
    }

    fn ask_tiles(&mut self) {
        self.ask(
            Inquiry::folder(grana_i18n::app::open_tile_folder(self.workspace.language)),
            |app, path| {
                if let Some(path) = path {
                    let transfer = app.session.open_path(path);
                    app.absorb(transfer);
                }
            },
        );
    }

    fn ask_image(&mut self) {
        let language = self.workspace.language;
        self.ask(
            Inquiry::choose(grana_i18n::app::open_microscopy_image(language))
                .filter(
                    grana_i18n::app::microscopy_image(language),
                    &grana_image::extensions(),
                )
                .filter("ZEISS CZI", &["czi"])
                .filter("Nikon ND2", &["nd2"])
                .filter("Leica LIF", &["lif"])
                .filter("Imaris IMS", &["ims"])
                .filter("OME-TIFF", &["ome.tif", "ome.tiff", "tif", "tiff"]),
            |app, path| {
                if let Some(path) = path {
                    let transfer = app.session.begin_load(path);
                    app.absorb(transfer);
                }
            },
        );
    }

    fn ask_project(&mut self) {
        let language = self.workspace.language;
        self.ask(
            Inquiry::choose(grana_i18n::app::open_grana_project(language)).filter(
                grana_i18n::app::grana_project(language),
                &[grana_session::PROJECT_EXTENSION],
            ),
            |app, path| {
                if let Some(path) = path {
                    let transfer = app.session.begin_project(path);
                    app.absorb(transfer);
                }
            },
        );
    }

    fn ask_package(&mut self) {
        self.ask(
            Inquiry::folder(grana_i18n::app::open_grana_package(self.workspace.language)),
            |app, path| {
                if let Some(path) = path {
                    let transfer = app.session.begin_package(path);
                    app.absorb(transfer);
                }
            },
        );
    }

    pub(super) fn ask_project_path(
        &mut self,
        choose: bool,
        answer: impl FnOnce(&mut App, Option<PathBuf>) + 'static,
    ) {
        if !choose && let Some(path) = self.session.project() {
            answer(self, Some(path.to_path_buf()));
            return;
        }
        let language = self.workspace.language;
        let suggested = self.session.suggested_project();
        self.ask(
            Inquiry::save(grana_i18n::app::save_grana_project(language), suggested).filter(
                grana_i18n::app::grana_project(language),
                &[grana_session::PROJECT_EXTENSION],
            ),
            answer,
        );
    }
}
