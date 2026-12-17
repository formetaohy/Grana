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
        camera: Option<CameraState>,
    ) -> Self {
        Self {
            scene: scene.state(),
            measure: measure.state(scene),
            animations: animations.clone(),
            export,
            views: views.to_vec(),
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

#[cfg(test)]
mod tests {
    use super::*;

    fn edit(action: Action) -> Edit {
        Edit::new(action)
    }

    fn history() -> History<u8> {
        History::default()
    }

    fn record(history: &mut History<u8>, action: Action, snapshot: u8) {
        history.redo.clear();
        history.last = Some((edit(action), Instant::now()));
        Entry::push(
            &mut history.undo,
            Entry {
                edit: edit(action),
                snapshot,
            },
        );
    }

    fn undo_len(history: &History<u8>) -> usize {
        history.undo.len()
    }

    fn redo_len(history: &History<u8>) -> usize {
        history.redo.len()
    }

    #[test]
    fn recording_beyond_the_cap_drops_the_oldest_entry() {
        let mut history = history();
        for value in 0..(MAX_ENTRIES as u8 + 1) {
            record(&mut history, Action::Keyframe, value);
        }
        assert_eq!(undo_len(&history), MAX_ENTRIES);
        let mut undos = 0;
        while history.undo_entry(0).is_some() {
            undos += 1;
        }
        assert_eq!(
            undos, MAX_ENTRIES,
            "the cap keeps the newest entries, not one more"
        );
    }

    #[test]
    fn alternating_undo_and_redo_never_outgrows_the_cap() {
        let mut history = history();
        for value in 0..MAX_ENTRIES as u8 {
            record(&mut history, Action::Keyframe, value);
        }
        for round in 0..MAX_ENTRIES * 3 {
            let before = undo_len(&history) + redo_len(&history);
            if round % 2 == 0 {
                assert!(history.undo_entry(7).is_some());
            } else {
                assert!(history.redo_entry(9).is_some());
            }
            assert!(
                undo_len(&history) <= MAX_ENTRIES,
                "the undo stack stays capped while redoing"
            );
            assert!(
                redo_len(&history) <= MAX_ENTRIES,
                "the redo stack stays capped while undoing"
            );
            assert_eq!(
                undo_len(&history) + redo_len(&history),
                before,
                "undo and redo move entries instead of copying them"
            );
        }
    }

    #[test]
    fn a_full_undo_round_trip_restores_every_recorded_edit() {
        let mut history = history();
        for value in 0..MAX_ENTRIES as u8 {
            record(&mut history, Action::Keyframe, value);
        }
        for _ in 0..MAX_ENTRIES {
            assert!(history.undo_entry(0).is_some());
        }
        assert!(history.undo_entry(0).is_none(), "the undo stack is empty");
        assert_eq!(redo_len(&history), MAX_ENTRIES);
        for _ in 0..MAX_ENTRIES {
            assert!(
                history.redo_entry(0).is_some(),
                "every undone edit redoes after cycling at the cap"
            );
        }
        assert_eq!(undo_len(&history), MAX_ENTRIES);
        assert_eq!(redo_len(&history), 0);
    }

    #[test]
    fn recording_clears_the_redo_stack() {
        let mut history = history();
        record(&mut history, Action::Keyframe, 1);
        record(&mut history, Action::Keyframe, 2);
        assert!(history.undo_entry(0).is_some());
        assert_eq!(redo_len(&history), 1);
        record(&mut history, Action::Keyframe, 3);
        assert_eq!(
            redo_len(&history),
            0,
            "a fresh edit abandons the redone state"
        );
    }

    #[test]
    fn undo_and_redo_report_the_pending_actions() {
        let mut history = history();
        assert_eq!(history.undo_action(), None);
        record(&mut history, Action::NamedView, 1);
        assert_eq!(history.undo_action(), Some(Action::NamedView));
        assert!(history.undo_entry(0).is_some());
        assert_eq!(history.undo_action(), None);
        assert_eq!(history.redo_action(), Some(Action::NamedView));
    }
}
