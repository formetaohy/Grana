use std::time::Duration;

use grana_display::SurfaceSize;
use grana_editor::Frame;

use super::App;

impl App {
    pub(super) fn run_ui(&mut self, size: SurfaceSize) -> (Frame, Option<Duration>) {
        let App {
            surface,
            session,
            engine,
            panes,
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
        let mut actions = std::mem::take(&mut self.messages);
        actions.extend(
            surface
                .ui
                .update(points, size.scale(), self.start.elapsed().as_secs_f64()),
        );
        if surface.ui.take_dismiss() && workspace.prompt.is_none() {
            actions.push(if session.stitch().is_some() {
                grana_editor::Message::Command(grana_session::Command::CancelStitch)
            } else {
                grana_editor::Message::DismissModal
            });
        }
        let failure = engine.as_ref().and_then(|engine| {
            (0..panes.active())
                .find_map(|index| engine.failure(grana_render::SlotId::new(index as u32)))
        });
        let view = session.view(export.progress(), output.as_deref(), failure);
        panes.set_surface(size);
        let frame = grana_editor::build(&mut surface.ui, actions, &view, panes, workspace);
        let wait = surface.ui.finish();
        (frame, wait)
    }

    pub(super) fn dispatch(&mut self, message: grana_editor::Message) {
        self.messages.push(message);
        self.request_redraw();
    }
}
