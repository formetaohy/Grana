use std::collections::HashMap;
use std::sync::Arc;

use grana_exec::Role;
use grana_i18n::notice::Notice;
use grana_i18n::task::Label;
use grana_pipeline::surface::{self, Cache, Outcome};
use grana_scene::{ObjectFrame, Scene};

use super::Session;
use crate::task::Progress;

const TRIES: u32 = 3;

struct Trace {
    channel: usize,
    time: u32,
    task: Progress<Result<Outcome, grana_i18n::Fault>>,
}

enum Lift {
    Absent,
    Failed,
}

#[derive(Default)]
pub(super) struct Surfaces {
    tracing: Option<Trace>,
    lifted: HashMap<(usize, u32), Lift>,
    tried: HashMap<(usize, u32), (u32, grana_i18n::Fault)>,
}

impl Surfaces {
    pub(super) fn busy(&self) -> bool {
        self.tracing.is_some()
    }

    pub(super) fn progress(&self) -> Option<(Label, usize, usize)> {
        let tracing = self.tracing.as_ref()?;
        let (done, total) = tracing.task.progress();
        Some((Label::Surfaces, done, total))
    }

    pub(super) fn clear(&mut self) {
        self.tracing = None;
        self.lifted.clear();
        self.tried.clear();
    }

    fn settled(&self, scene: &Scene, cache: &Cache) -> bool {
        if self.tracing.is_some() {
            return false;
        }
        let time = scene.time();
        (0..scene.channels.len()).all(|channel| {
            !surface::wanted(scene, channel)
                || cache.peek(channel, time).is_some()
                || self.lifted.contains_key(&(channel, time))
        })
    }

    fn poll(&mut self, scene: &mut Scene) -> (bool, Option<Notice>) {
        let Some(tracing) = self.tracing.as_mut() else {
            return (false, None);
        };
        let channel = tracing.channel;
        let time = tracing.time;
        match tracing.task.poll() {
            crate::task::Poll::Event(Ok(Outcome::Traced(held))) => {
                self.tracing = None;
                self.tried.remove(&(channel, time));
                grana_log::info!(
                    target: "grana::session",
                    channel,
                    time,
                    triangles = held.surface_set().triangles(),
                    "the channel surface is ready"
                );
                if let Some(set) = scene.traced_object(channel)
                    && let Err(fault) =
                        scene.install(set, time, ObjectFrame::Surfaces(held.surface_set().clone()))
                {
                    return (true, self.attempt(channel, time, fault));
                }
                (true, None)
            }
            crate::task::Poll::Event(Ok(Outcome::Empty)) => {
                self.tracing = None;
                if let Some(set) = scene.traced_object(channel)
                    && let Err(fault) = scene.install_optional(set, time, None)
                {
                    return (true, self.attempt(channel, time, fault));
                }
                grana_log::info!(
                    target: "grana::session",
                    channel,
                    time,
                    "the labels hold no surface to trace"
                );
                self.lifted.insert((channel, time), Lift::Absent);
                (true, None)
            }
            crate::task::Poll::Event(Ok(Outcome::Cancelled)) => {
                self.tracing = None;
                (true, None)
            }
            crate::task::Poll::Event(Err(fault)) => {
                self.tracing = None;
                (true, self.attempt(channel, time, fault))
            }
            crate::task::Poll::Empty => (false, None),
            crate::task::Poll::Closed => {
                self.tracing = None;
                let fault = grana_i18n::Fault::InternalFault {
                    subject: "the surface trace".to_string(),
                    detail: "the task stopped before it traced".to_string(),
                };
                (true, self.attempt(channel, time, fault))
            }
        }
    }

    fn attempt(&mut self, channel: usize, time: u32, fault: grana_i18n::Fault) -> Option<Notice> {
        grana_log::warn!(
            target: "grana::session",
            channel,
            time,
            %fault,
            "the channel surface failed"
        );
        let key = (channel, time);
        let count = self.tried.get(&key).map_or(0, |(count, _)| *count) + 1;
        if count < TRIES {
            self.tried.insert(key, (count, fault));
            return None;
        }
        self.tried.remove(&key);
        let (_, fault) = self
            .tried
            .remove(&key)
            .expect("a surface that used its attempts keeps their last fault");
        grana_log::error!(
            target: "grana::session",
            channel,
            time,
            %fault,
            "the channel surface used its attempts and was lifted"
        );
        self.lifted.insert(key, Lift::Failed);
        Some(Notice::SurfaceTraceFailed(fault))
    }

    fn ensure(&mut self, scene: &Scene, cache: Arc<Cache>) {
        if self.tracing.is_some() {
            return;
        }
        let time = scene.time();
        if self.lifted.len() + self.tried.len() > 32 {
            self.lifted.retain(|(_, failed), _| *failed == time);
            self.tried.retain(|(_, failed), _| *failed == time);
        }
        let Some(channel) = (0..scene.channels.len()).find(|channel| {
            surface::wanted(scene, *channel)
                && cache.peek(*channel, time).is_none()
                && !self.lifted.contains_key(&(*channel, time))
        }) else {
            return;
        };
        self.tracing = Some(Trace {
            channel,
            time,
            task: Progress::spawn(Role::Compute, move |cancel, progress| {
                cache.get(channel, time, cancel, &mut |done, total| {
                    progress(done, total)
                })
            }),
        });
    }
}

impl Session {
    pub fn surface_cache(&self) -> Option<Arc<Cache>> {
        self.traced_cache.as_ref().map(Arc::clone)
    }

    pub fn surfaces_settled(&self) -> bool {
        match (self.scene.as_ref(), self.traced_cache.as_ref()) {
            (Some(scene), Some(cache)) => self.traced.settled(scene, cache),
            _ => true,
        }
    }

    pub fn surface_progress(&self) -> Option<(Label, usize, usize)> {
        self.traced.progress()
    }

    pub(super) fn poll_surfaces(&mut self) -> bool {
        let reported = match (self.scene.as_mut(), self.traced_cache.as_ref()) {
            (Some(scene), Some(_)) => self.traced.poll(scene),
            _ => (false, None),
        };
        if let Some(notice) = reported.1 {
            self.notices.say(crate::Message::error(notice));
        }
        reported.0
    }

    pub(super) fn ensure_surfaces(&mut self) {
        if self.loading.is_some() {
            return;
        }
        let Self {
            scene,
            traced,
            traced_cache,
            channels,
            notices,
            ..
        } = self;
        let (Some(scene), Some(channels)) = (scene.as_ref(), channels.as_ref()) else {
            return;
        };
        if traced_cache
            .as_ref()
            .is_none_or(|cache| cache.stamp() != surface::stamp(scene) || !cache.holds(channels))
        {
            match Cache::new(Arc::clone(channels), scene) {
                Ok(cache) => {
                    *traced_cache = Some(Arc::new(cache));
                    traced.clear();
                }
                Err(fault) => {
                    notices.say(crate::Message::error(Notice::fault(fault)));
                    return;
                }
            }
        }
        let cache = Arc::clone(traced_cache.as_ref().expect("the surface cache is ready"));
        traced.ensure(scene, cache);
    }
}
