use std::sync::Arc;

use grana_base::sync::{Cancel, Mutex};

use grana_base::exec::{Executor, Job, Priority, Role};
use grana_pipeline::surface::{self, Cache};
use grana_scene::{ObjectFrame, Scene};

pub(crate) struct Traced {
    cache: Arc<Cache>,
    prefetch: Mutex<Option<(u32, Job)>>,
}

impl Traced {
    pub(crate) fn new(cache: Arc<Cache>) -> Self {
        Self {
            cache,
            prefetch: Mutex::new(None),
        }
    }
}

impl Drop for Traced {
    fn drop(&mut self) {
        let held = self.prefetch.lock_or_reset(|held| *held = None).take();
        if let Some((_, job)) = held {
            job.cancel();
        }
    }
}

impl grana_offscreen::Surfaces for Traced {
    fn frame(
        &self,
        scene: &Scene,
        time: u32,
        cancel: &Cancel,
    ) -> Result<Vec<(usize, ObjectFrame)>, grana_base::fault::Fault> {
        let mut traced = Vec::new();
        for channel in 0..scene.channels.len() {
            if !surface::wanted(scene, channel) {
                continue;
            }
            match self.cache.get(channel, time, cancel, &mut |_, _| {})? {
                surface::Outcome::Traced(held) => {
                    traced.push((channel, ObjectFrame::Surfaces(held.surface_set().clone())))
                }
                surface::Outcome::Empty => {}
                surface::Outcome::Cancelled => break,
            }
        }
        Ok(traced)
    }

    fn prefetch(&self, scene: &Scene, time: u32) {
        let channels = (0..scene.channels.len())
            .filter(|channel| surface::wanted(scene, *channel))
            .collect::<Vec<_>>();
        if channels.is_empty() {
            return;
        }
        let mut held = self.prefetch.lock_or_reset(|held| *held = None);
        if held.as_ref().is_some_and(|(pending, _)| *pending == time) {
            return;
        }
        if let Some((_, job)) = held.take() {
            job.cancel();
        }
        let cache = Arc::clone(&self.cache);
        let submitted =
            Executor::lane(Role::Compute).submit_with(Priority::Background, move |cancel| {
                for channel in channels {
                    if cancel.cancelled() {
                        break;
                    }
                    let _ = cache.get(channel, time, cancel, &mut |_, _| {});
                }
            });
        match submitted {
            Ok(job) => *held = Some((time, job)),
            Err(fault) => grana_base::alert!("{fault}"),
        }
    }
}
