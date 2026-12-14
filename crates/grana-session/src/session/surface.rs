use std::collections::HashMap;
use std::sync::Arc;
use std::time::Instant;

use grana_exec::Role;
use grana_i18n::notice::Notice;
use grana_i18n::task::Label;
use grana_pipeline::surface::{self, Cache, Outcome};
use grana_scene::{ObjectFrame, Scene};

use super::Session;
use super::feed::Backoff;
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

struct CacheFailure {
    stamp: u64,
    backoff: Backoff,
}

#[derive(Default)]
pub(super) struct Surfaces {
    tracing: Option<Trace>,
    lifted: HashMap<(usize, u32), Lift>,
    tried: HashMap<(usize, u32), (u32, grana_i18n::Fault)>,
    cache_failure: Option<CacheFailure>,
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
        self.cache_failure = None;
    }

    fn cache_waiting(&self, stamp: u64, now: Instant) -> bool {
        match &self.cache_failure {
            Some(failure) if failure.stamp == stamp => !failure.backoff.due(now),
            _ => false,
        }
    }

    fn fail_cache(&mut self, stamp: u64, fault: grana_i18n::Fault, now: Instant) -> bool {
        let previous = match &self.cache_failure {
            Some(failure) if failure.stamp == stamp => Some(failure.backoff),
            _ => None,
        };
        let report = previous.is_none();
        let backoff = Backoff::failed(previous, now, true);
        grana_log::warn!(
            target: "grana::session",
            stamp,
            %fault,
            "the channel surface cache could not be built"
        );
        self.cache_failure = Some(CacheFailure { stamp, backoff });
        report
    }

    fn settled(&self, scene: &Scene, cache: &Cache) -> bool {
        if self.tracing.is_some() {
            return false;
        }
        let time = scene.time();
        (0..scene.channels.len()).all(|channel| {
            !surface::wanted(scene, channel)
                || cache.peek(channel, time).is_ok_and(|held| held.is_some())
                || self.lifted.contains_key(&(channel, time))
        })
    }

    fn poll(&mut self, scene: &mut Scene) -> (bool, Option<Notice>) {
        let Some(tracing) = self.tracing.as_mut() else {
            return (false, None);
        };
        let channel = tracing.channel;
        let time = tracing.time;
        match crate::task::folded(tracing.task.poll(), "the surface trace") {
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
                && cache
                    .peek(*channel, time)
                    .map_or(true, |held| held.is_none())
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

    pub(crate) fn surface_progress(&self) -> Option<(Label, usize, usize)> {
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
        let stamp = surface::stamp(scene);
        if traced_cache
            .as_ref()
            .is_none_or(|cache| cache.stamp() != stamp || !cache.holds(channels))
        {
            let now = Instant::now();
            if traced.cache_waiting(stamp, now) {
                return;
            }
            match Cache::new(Arc::clone(channels), scene) {
                Ok(cache) => {
                    *traced_cache = Some(Arc::new(cache));
                    traced.clear();
                }
                Err(fault) => {
                    let report = traced.fail_cache(stamp, fault.clone(), now);
                    if report {
                        notices.say(crate::Message::error(Notice::fault(fault)));
                    }
                    return;
                }
            }
        }
        let cache = Arc::clone(traced_cache.as_ref().expect("the surface cache is ready"));
        traced.ensure(scene, cache);
    }
}

#[cfg(test)]
mod tests {
    use super::Session;
    use crate::Command;
    use std::path::PathBuf;
    use std::sync::Arc;
    use zarrs::array::data_type::uint8;
    use zarrs::array::{ArrayBuilder, ArraySubset, FillValue};
    use zarrs::filesystem::FilesystemStore;
    use zarrs::group::GroupBuilder;
    use zarrs::storage::ReadableWritableStorageTraits;

    fn binary_fixture() -> PathBuf {
        let root =
            std::env::temp_dir().join(format!("grana-session-binary-label-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let root = root.join("image.ome.zarr");
        std::fs::create_dir_all(&root).expect("the fixture directory is created");
        let store: Arc<dyn ReadableWritableStorageTraits> =
            Arc::new(FilesystemStore::new(&root).expect("the fixture store opens"));
        let mut attributes = serde_json::Map::new();
        attributes.insert(
            "multiscales".to_string(),
            serde_json::json!([{
                "version": "0.4",
                "name": "fixture",
                "axes": [
                    { "name": "t", "type": "time" },
                    { "name": "c", "type": "channel" },
                    { "name": "z", "type": "space", "unit": "micrometer" },
                    { "name": "y", "type": "space", "unit": "micrometer" },
                    { "name": "x", "type": "space", "unit": "micrometer" },
                ],
                "datasets": [{
                    "path": "0",
                    "coordinateTransformations": [
                        { "type": "scale", "scale": [1.0, 1.0, 1.0, 1.0, 1.0] }
                    ],
                }],
            }]),
        );
        attributes.insert(
            "omero".to_string(),
            serde_json::json!({
                "channels": [{
                    "label": "mask",
                    "window": { "min": 0.0, "max": 1.0 },
                }],
            }),
        );
        attributes.insert(
            "image-label".to_string(),
            serde_json::json!({ "version": "0.1", "source": "fixture" }),
        );
        let mut builder = GroupBuilder::new();
        builder.attributes(attributes);
        builder
            .build(store.clone(), "/")
            .expect("the fixture group builds")
            .store_metadata()
            .expect("the fixture group metadata writes");
        let array = ArrayBuilder::new(
            vec![2, 1, 4, 16, 16],
            vec![2, 1, 4, 16, 16],
            uint8(),
            FillValue::from(0u8),
        )
        .build(store.clone(), "/0")
        .expect("the fixture array builds");
        array
            .store_metadata()
            .expect("the fixture array metadata writes");
        let mut values = vec![0u8; 2 * 4 * 16 * 16];
        for time in 0..2u32 {
            for z in 1..3usize {
                for y in 4..12usize {
                    for x in 4..12usize {
                        let index = ((time as usize * 4 + z) * 16 + y) * 16 + x + time as usize * 2;
                        if index < values.len() {
                            values[index] = 1;
                        }
                    }
                }
            }
        }
        array
            .store_array_subset(
                &ArraySubset::new_with_ranges(&[0..2, 0..1, 0..4, 0..16, 0..16]),
                &values,
            )
            .expect("the fixture voxels write");
        root
    }

    fn until(session: &mut Session, done: impl Fn(&Session) -> bool, what: &str) {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
        while !done(session) {
            assert!(
                std::time::Instant::now() < deadline,
                "the session never reached {what}"
            );
            session.poll();
            session.sync_measure();
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        session.poll();
        session.sync_measure();
    }

    fn traced_objects(session: &Session, time: u32) -> usize {
        let Some(scene) = session.scene() else {
            return 0;
        };
        let Some(set) = scene.traced_object(0) else {
            return 0;
        };
        let Some(object) = scene.objects.get(set) else {
            return 0;
        };
        let Ok(Some(frame)) = object.frame_shared(time) else {
            return 0;
        };
        match frame.as_ref() {
            grana_scene::ObjectFrame::Surfaces(frame) => frame.objects().len(),
            _ => 0,
        }
    }

    #[test]
    fn a_binary_label_surface_generates_frames_and_updates_the_measure_table() {
        crate::test_ledger();
        let path = binary_fixture();
        let mut session = Session::new();
        session.execute(Command::OpenPath(path.clone()));
        until(
            &mut session,
            |session| session.scene().is_some() && session.loading().is_none(),
            "the binary label dataset",
        );
        let scene = session.scene().expect("the binary label opens");
        assert_eq!(
            scene.channel(0).semantics(),
            grana_volume::VoxelSemantics::Presence,
            "the fixture is a binary presence domain"
        );
        let traced = scene
            .traced_object(0)
            .expect("a label channel carries a traced object set");
        session.execute(Command::SetObjectVisible {
            set: traced,
            visible: true,
        });
        until(
            &mut session,
            |session| traced_objects(session, 0) > 0,
            "the traced surface of frame 0",
        );
        session.execute(Command::SetTime(1));
        until(
            &mut session,
            |session| traced_objects(session, 1) > 0,
            "the traced surface of frame 1",
        );
        session.execute(Command::SetMeasureSet(Some(traced)));
        until(
            &mut session,
            |session| {
                session
                    .measure()
                    .table()
                    .is_some_and(|table| table.rows() >= 2)
            },
            "a measure table holding both traced frames",
        );
        let _ = std::fs::remove_dir_all(path.parent().expect("the fixture directory has a parent"));
    }
}
