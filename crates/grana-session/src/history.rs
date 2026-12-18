use std::time::{Duration, Instant};

use grana_animation::Animations;
use grana_display::CameraState;
use grana_project::{Export, NamedView};
use grana_scene::{Measure, MeasureState, Scene, SceneState};
use grana_volume::Pyramid;

use crate::command::{Action, Edit};

const MAX_ENTRIES: usize = 64;
const COALESCE: Duration = Duration::from_millis(600);

pub(crate) struct Snapshot {
    pub(crate) scene: SceneState,
    pub(crate) measure: MeasureState,
    pub(crate) animations: Animations,
    pub(crate) export: Export,
    pub(crate) views: Vec<NamedView>,
    pub(crate) figure: grana_board::Figure,
    pub(crate) camera: Option<CameraState>,
    pub(crate) pyramid: Pyramid,
}

impl Snapshot {
    pub(crate) fn capture(
        scene: &Scene,
        measure: &Measure,
        animations: &Animations,
        export: Export,
        views: &[NamedView],
        figure: &grana_board::Figure,
        camera: Option<CameraState>,
    ) -> Self {
        Self {
            scene: scene.state(),
            measure: measure.state(scene),
            animations: animations.clone(),
            export,
            views: views.to_vec(),
            figure: figure.clone(),
            camera,
            pyramid: scene.dataset.pyramid().clone(),
        }
    }
}

struct Entry<T> {
    edit: Edit,
    snapshot: T,
}

impl<T> Entry<T> {
    fn push(stack: &mut Vec<Self>, entry: Self) {
        stack.push(entry);
        if stack.len() > MAX_ENTRIES {
            stack.remove(0);
        }
    }
}

pub(crate) enum Undo {
    Coalesced,
    Snapshot(Box<Snapshot>),
}

pub(crate) struct History<T = Snapshot> {
    undo: Vec<Entry<T>>,
    redo: Vec<Entry<T>>,
    last: Option<(Edit, Instant)>,
}

impl<T> Default for History<T> {
    fn default() -> Self {
        Self {
            undo: Vec::new(),
            redo: Vec::new(),
            last: None,
        }
    }
}

impl<T> History<T> {
    pub(crate) fn coalesces(&self, edit: &Edit) -> bool {
        self.last.is_some_and(|(last, at)| {
            last.action() == edit.action()
                && last.target() == edit.target()
                && edit.continuous()
                && Instant::now().duration_since(at) <= COALESCE
        })
    }

    fn undo_entry(&mut self, current: T) -> Option<(Edit, T)> {
        let entry = self.undo.pop()?;
        Entry::push(
            &mut self.redo,
            Entry {
                edit: entry.edit,
                snapshot: current,
            },
        );
        self.last = None;
        Some((entry.edit, entry.snapshot))
    }

    fn redo_entry(&mut self, current: T) -> Option<(Edit, T)> {
        let entry = self.redo.pop()?;
        Entry::push(
            &mut self.undo,
            Entry {
                edit: entry.edit,
                snapshot: current,
            },
        );
        self.last = None;
        Some((entry.edit, entry.snapshot))
    }

    pub(crate) fn clear(&mut self) {
        self.undo.clear();
        self.redo.clear();
        self.last = None;
    }

    pub(crate) fn undo_action(&self) -> Option<Action> {
        self.undo.last().map(|entry| entry.edit.action())
    }

    pub(crate) fn redo_action(&self) -> Option<Action> {
        self.redo.last().map(|entry| entry.edit.action())
    }
}

impl History<Snapshot> {
    pub(crate) fn record(&mut self, edit: Edit, undo: Undo) {
        self.redo.clear();
        self.last = Some((edit, Instant::now()));
        let Undo::Snapshot(snapshot) = undo else {
            return;
        };
        Entry::push(
            &mut self.undo,
            Entry {
                edit,
                snapshot: *snapshot,
            },
        );
    }

    pub(crate) fn undo(&mut self, current: Snapshot) -> Option<(Edit, Snapshot)> {
        self.undo_entry(current)
    }

    pub(crate) fn redo(&mut self, current: Snapshot) -> Option<(Edit, Snapshot)> {
        self.redo_entry(current)
    }
}
