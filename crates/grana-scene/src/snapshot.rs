use grana_graphics::Overlay;

use crate::dataset::Dataset;
use crate::object_set::ObjectSetId;
use crate::scene::Scene;
use crate::state::SceneState;

pub struct Snapshot {
    dataset: Dataset,
    state: SceneState,
    overlays: Vec<(ObjectSetId, Overlay)>,
    free_overlays: Vec<Overlay>,
}

impl Scene {
    pub fn snapshot(&self) -> Snapshot {
        Snapshot {
            dataset: self.stored_dataset(),
            state: self.state(),
            overlays: self.overlays.snapshot(),
            free_overlays: self.overlays.free().to_vec(),
        }
    }
}

impl Snapshot {
    pub fn into_scene(self) -> Scene {
        let mut scene = Scene::new(self.dataset);
        scene
            .restore(self.state)
            .expect("a scene snapshot matches the dataset it captured");
        for (set, overlay) in self.overlays {
            scene.overlays.set(set, overlay);
        }
        for overlay in self.free_overlays {
            scene.overlays.push(overlay);
        }
        scene
    }
}
