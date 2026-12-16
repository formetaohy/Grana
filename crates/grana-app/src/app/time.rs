use std::time::Duration;

use grana_animation::Keyframe;
use grana_render::Delivery;

use super::{App, PLAYBACK_INTERVAL, STREAM_POLL};

impl App {
    pub(super) fn playback_delay(&self) -> Duration {
        self.workspace
            .playback
            .delay(PLAYBACK_INTERVAL)
            .min(STREAM_POLL)
    }

    pub(super) fn delivery(&self) -> Delivery {
        match self.capture.as_ref() {
            Some(snapshot) => Delivery::captured(snapshot.samples()),
            None => Delivery::IMMEDIATE,
        }
    }

    pub(super) fn set_keyframe(&mut self) {
        let Some(scene) = self.session.scene() else {
            return;
        };
        let duration = self.session.timeline().duration();
        let at = self.workspace.playback.position.clamp(0.0, duration);
        let key = Keyframe {
            at,
            time: scene.time(),
            camera: self.panes.pane(0).camera().state(),
        };
        let index = self.session.insert_keyframe(key);
        self.workspace.playback.position = at;
        self.workspace.playback.selected = Some(index);
        self.output = None;
        self.request_redraw();
    }

    pub(super) fn advance_time(&mut self) {
        if self.workspace.playback.previewing() {
            self.workspace.flight = None;
            let timeline = self.session.timeline();
            if timeline.is_empty() {
                self.workspace.playback.pause();
                return;
            }
            self.workspace.playback.advance(timeline.duration());
            self.pose_animation();
        } else if self.workspace.playback.playing() {
            let Some(scene) = self.session.scene().filter(|scene| scene.frame_count() > 1) else {
                self.workspace.playback.pause();
                return;
            };
            let complete = self.frames().all(grana_render::FrameInfo::complete);
            if complete && self.workspace.playback.step(PLAYBACK_INTERVAL) {
                self.session
                    .set_time((scene.time() + 1) % scene.frame_count());
            }
        }
    }

    pub(super) fn advance_flight(&mut self) {
        let Some((pane, flight, started)) = self.workspace.flight else {
            return;
        };
        if pane >= self.panes.active() {
            self.workspace.flight = None;
            return;
        }
        let elapsed = started.elapsed().as_secs_f32();
        if elapsed >= flight.span() {
            self.panes
                .pane_mut(pane)
                .camera_mut()
                .restore(flight.target());
            self.workspace.flight = None;
            return;
        }
        self.panes
            .pane_mut(pane)
            .camera_mut()
            .restore(flight.sample(elapsed));
    }

    pub(super) fn flying(&self) -> bool {
        self.workspace.flight.is_some()
    }

    pub(super) fn pose_animation(&mut self) {
        let position = self.workspace.playback.position;
        if let Some(sample) = self.session.timeline().sample(position) {
            self.panes.primary_mut().camera_mut().restore(sample.camera);
            self.session.set_time(sample.time);
        }
    }

    pub(super) fn toggle_play(&mut self) {
        let Some(scene) = self.session.scene() else {
            return;
        };
        if scene.frame_count() <= 1 {
            return;
        }
        self.workspace
            .playback
            .play(!self.workspace.playback.playing());
        self.request_redraw();
    }

    pub(super) fn step_slice(&mut self, steps: i32) {
        let Some(scene) = self.session.scene() else {
            return;
        };
        self.workspace.flight = None;
        grana_editor::slice_step(scene, self.panes.focused_pane_mut().camera_mut(), steps);
    }

    pub(super) fn step_time(&mut self, delta: i64) {
        let Some(scene) = self.session.scene() else {
            return;
        };
        let frames = scene.frame_count();
        if frames <= 1 {
            return;
        }
        let time = (i64::from(scene.time()) + delta).rem_euclid(i64::from(frames)) as u32;
        self.workspace.playback.pause();
        self.session.set_time(time);
    }
}
