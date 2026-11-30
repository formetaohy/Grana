use std::time::Duration;

use grana_display::SurfaceSize;
use grana_editor::Frame;
use grana_session::{Session, SessionView};

use super::App;

fn shortfall(engine: Option<&grana_engine::Engine>) -> grana_session::Shortfall {
    let Some(engine) = engine else {
        return grana_session::Shortfall::default();
    };
    let info = engine.info();
    grana_session::Shortfall {
        blocks: info.view.unavailable,
        demand: info.view.demand,
        resident: info.view.resident,
        capacity: info.view.capacity,
        level: info.view.level,
        truncated: info.truncated,
        starved: info.starved,
        awaiting: info.awaiting,
    }
}

pub(super) fn session_view<'a>(
    session: &'a Session,
    export: Option<(u32, u32)>,
    export_message: Option<&str>,
    failure: Option<&'a str>,
    shortfall: grana_session::Shortfall,
) -> SessionView<'a> {
    SessionView {
        access: session.access(),
        revision: session.revision(),
        scene: session.scene(),
        measure: session.measure(),
        measuring: session.measuring(),
        timeline: session.timeline(),
        jobs: session.progress(),
        localizations: session.localizations(),
        io: session.io(
            export,
            export_message.map(str::to_owned),
            failure,
            shortfall,
        ),
        batch: session.batch(),
        stitch: session.stitch().map(|stitch| stitch.view()),
        history: session.history(),
        series: session.series(),
        plate: session.plate(),
        labels: session.label_images(),
        views: session.views(),
        recent: session.recent(),
        import: session.import(),
        recovery: session.recovery(),
        export: session.export(),
    }
}

impl App {
    pub(super) fn run_ui(&mut self, size: SurfaceSize) -> (Frame, Option<Duration>) {
        let App {
            surface,
            session,
            engine,
            camera,
            stage,
            workspace,
            export,
            output,
            chrome,
            ..
        } = self;
        let Some(surface) = surface.as_mut() else {
            return (Frame::default(), None);
        };
        let points = size.points();
        surface.ui.set_language(workspace.language);
        workspace.chrome = chrome.view(&surface.window);
        workspace.chrome.close_only = session.scene().is_none();
        let actions = surface
            .ui
            .update(points, size.scale(), self.start.elapsed().as_secs_f64());
        let failure = engine.as_ref().and_then(grana_engine::Engine::failure);
        let shortfall = shortfall(engine.as_ref());
        let view = session_view(
            session,
            export.progress(),
            output.as_deref(),
            failure,
            shortfall,
        );
        stage.set_surface(size);
        let frame = grana_editor::build(&mut surface.ui, actions, &view, camera, stage, workspace);
        let wait = surface.ui.finish();
        (frame, wait)
    }

    pub(super) fn dispatch(&mut self, message: grana_editor::Message) -> bool {
        let frame = {
            let App {
                surface,
                session,
                engine,
                camera,
                stage,
                workspace,
                export,
                output,
                ..
            } = self;
            let Some(surface) = surface.as_mut() else {
                return false;
            };
            let size = surface.size();
            let failure = engine.as_ref().and_then(grana_engine::Engine::failure);
            let shortfall = shortfall(engine.as_ref());
            let view = session_view(
                session,
                export.progress(),
                output.as_deref(),
                failure,
                shortfall,
            );
            stage.set_surface(size);
            let mut frame = Frame::default();
            grana_editor::apply(
                &mut surface.ui,
                vec![message],
                &view,
                camera,
                stage,
                workspace,
                &mut frame,
            );
            frame
        };
        let Frame {
            commands,
            window,
            prompt,
            ..
        } = frame;
        if let Some(choice) = prompt {
            self.resolve_prompt(choice);
            if self.exiting {
                return true;
            }
        }
        let exited = self.apply(commands);
        if self.consume_update() {
            return true;
        }
        self.perform_window(window);
        exited || self.exiting
    }
}
