use std::cell::RefCell;
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};

use grana_figure::{Label, LabelScratch, Legend};
use grana_i18n::Language;
use grana_scene::{Item, Scene};

#[derive(Default)]
pub(crate) struct Overlay {
    stamp: Option<u64>,
    labels: Vec<Label>,
    legends: Vec<Legend>,
    fault: Option<String>,
    language: Option<Language>,
    scratch: RefCell<LabelScratch>,
}

impl Overlay {
    pub(crate) fn refresh(&mut self, scene: &Scene, language: Language) {
        let stamp = stamp(scene);
        if self.stamp == Some(stamp) && self.language == Some(language) {
            return;
        }
        self.stamp = Some(stamp);
        self.language = Some(language);
        self.fault = None;
        self.labels = match grana_figure::labels(scene, scene.time()) {
            Ok(labels) => labels,
            Err(fault) => {
                self.fault = Some(fault.to_string());
                Vec::new()
            }
        };
        self.legends = match grana_figure::legends(scene, language) {
            Ok(legends) => legends,
            Err(fault) => {
                self.fault = Some(fault.to_string());
                Vec::new()
            }
        };
    }

    pub(crate) fn labels(&self) -> &[Label] {
        &self.labels
    }

    pub(crate) fn scratch(&self) -> &RefCell<LabelScratch> {
        &self.scratch
    }

    pub(crate) fn legends(&self) -> &[Legend] {
        &self.legends
    }

    pub(crate) fn fault(&self) -> Option<&str> {
        self.fault.as_deref()
    }

    pub(crate) fn stamp(&self) -> u64 {
        self.stamp.unwrap_or(u64::MAX)
    }
}

fn stamp(scene: &Scene) -> u64 {
    let mut hasher = DefaultHasher::new();
    scene.time().hash(&mut hasher);
    let clip = scene.clip;
    clip.enabled().hash(&mut hasher);
    clip.normal().to_array().map(f32::to_bits).hash(&mut hasher);
    clip.offset().to_bits().hash(&mut hasher);
    for selection in scene.selections() {
        selection.set.raw().hash(&mut hasher);
        match selection.item {
            Item::Object(index) => {
                0u8.hash(&mut hasher);
                index.hash(&mut hasher);
            }
            Item::Track(index) => {
                1u8.hash(&mut hasher);
                index.hash(&mut hasher);
            }
        }
    }
    for set in scene.objects.iter() {
        set.id().raw().hash(&mut hasher);
        set.revision().raw().hash(&mut hasher);
        set.document().raw().hash(&mut hasher);
        set.frame_stamp(scene.time())
            .map_or(u64::MAX, |stamp| stamp.raw())
            .hash(&mut hasher);
        scene.shown(set).hash(&mut hasher);
    }
    hasher.finish()
}
