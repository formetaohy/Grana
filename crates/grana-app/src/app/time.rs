use std::time::{Duration, Instant};

use grana_animation::Keyframe;
use grana_render::Delivery;

use super::{App, PLAYBACK_INTERVAL, STREAM_POLL};

impl App {
    pub(super) fn playback_wait(&self) -> Duration {
        self.last_advance.map_or(Duration::ZERO, |last| {
            let elapsed = last.elapsed();
            match elapsed < PLAYBACK_INTERVAL {
                true => PLAYBACK_INTERVAL - elapsed,
                false => STREAM_POLL,
            }
        })
    }

    pub(super) fn playback_delay(&self) -> Duration {
        self.playback_wait().min(STREAM_POLL)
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
            look: scene.look(),
        };
        let index = self.session.insert_keyframe(key);
        self.workspace.playback.position = at;
        self.workspace.playback.selected = Some(index);
        self.output = None;
        self.request_redraw();
    }

    pub(super) fn advance_playback(&mut self) {
        if !self.workspace.playback.playing {
            return;
        }
        let Some(scene) = self.session.scene() else {
            self.workspace.playback.playing = false;
            return;
        };
        let frames = scene.frame_count();
        if frames <= 1 {
            self.workspace.playback.playing = false;
            return;
        }
        if !self.frame_info().complete() {
            return;
        }
        let current = scene.time();
        let now = Instant::now();
        let Some(last) = self.last_advance else {
            self.last_advance = Some(now);
            return;
        };
        let beats = (now.duration_since(last).as_nanos() / PLAYBACK_INTERVAL.as_nanos()) as u64;
        if beats == 0 {
            return;
        }
        let steps = beats.min(u64::from(frames - 1)) as u32;
        self.session.set_time((current + steps) % frames);
        self.workspace.playback.previewing = false;
        self.last_advance = Some(last + PLAYBACK_INTERVAL * steps);
    }

    pub(super) fn advance_animation(&mut self) {
        if !self.workspace.playback.previewing {
            return;
        }
        self.workspace.flight = None;
        let duration = self.session.timeline().duration();
        let now = Instant::now();
        if let Some(last) = self.last_animation.replace(now) {
            let elapsed = now.duration_since(last).as_secs_f32().min(0.25);
            self.workspace.playback.position =
                (self.workspace.playback.position + elapsed) % duration;
        }
        self.pose_animation();
    }

    pub(super) fn advance_flight(&mut self) {
        if self.workspace.playback.previewing {
            self.workspace.flight = None;
        }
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
            self.session.apply_look(&sample.look);
        }
    }

    pub(super) fn toggle_play(&mut self) {
        let Some(scene) = self.session.scene() else {
            return;
        };
        if scene.frame_count() <= 1 {
            return;
        }
        let playing = !self.workspace.playback.playing;
        self.workspace.playback.playing = playing;
        self.last_advance = playing.then(Instant::now);
        if playing {
            self.workspace.playback.previewing = false;
            self.last_animation = None;
        }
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
        self.workspace.playback.playing = false;
        self.workspace.playback.previewing = false;
        self.last_advance = None;
        self.last_animation = None;
        self.session.set_time(time);
    }
}
