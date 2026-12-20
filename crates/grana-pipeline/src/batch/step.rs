use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Arc;

use grana_i18n::Fault;
use grana_project::{LocalizationRecord, StepPatch, StepPosition, TrackPatch};
use grana_protocol::Step;
use grana_scene::{ObjectSetId, Scene};
use grana_store::SpillStore;
use grana_sync::Cancel;

use super::stage::Stages;
use crate::replay::{Position, Replay};

pub(super) const PREFIX: &str = "step:";

pub(super) fn key(position: Position) -> String {
    match position {
        Position::Enter { cursor } => format!("step:{cursor:04}:enter"),
        Position::Track { cursor, set } => {
            format!("step:{cursor:04}:track-{}", set.raw())
        }
    }
}

fn file_name(position: Position) -> String {
    match position {
        Position::Enter { cursor } => format!("step-{cursor:04}-enter.bin"),
        Position::Track { cursor, set } => {
            format!("step-{cursor:04}-track-{}.bin", set.raw())
        }
    }
}

fn project_position(position: Position) -> StepPosition {
    match position {
        Position::Enter { cursor } => StepPosition::enter(cursor),
        Position::Track { cursor, set } => StepPosition::tracking(cursor, set.raw()),
    }
}

fn pipeline_position(position: StepPosition) -> Position {
    match position.track {
        Some(raw) => Position::Track {
            cursor: position.cursor(),
            set: ObjectSetId::from_raw(raw).expect("a step checkpoint names a positive object set"),
        },
        None => Position::Enter {
            cursor: position.cursor(),
        },
    }
}

fn set_counts(set: &grana_scene::SetState) -> (usize, usize, usize, bool) {
    let objects = set
        .frames()
        .iter()
        .flatten()
        .map(grana_scene::Frame::objects)
        .sum();
    let tracks = set.tracks().map_or(0, grana_object::TrackSet::len);
    (
        set.frames().len(),
        objects,
        tracks,
        set.localization().is_some(),
    )
}

pub(super) fn summary(patch: &StepPatch, localization_total: usize) -> String {
    let mut text = format!("from={:?} to={:?}", patch.from, patch.to);
    for set in &patch.sets {
        let (frames, objects, tracks, localized) = set_counts(set);
        text.push_str(&format!(
            "|set:{}:frames={frames}:objects={objects}:tracks={tracks}:localized={localized}",
            set.id()
        ));
    }
    for track in &patch.tracks {
        text.push_str(&format!(
            "|tracks:{}:{}",
            track.set,
            track.tracks.as_ref().map_or(0, grana_object::TrackSet::len)
        ));
    }
    for (set, _) in &patch.localization_sources {
        text.push_str(&format!("|localization_source:{set}"));
    }
    text.push_str(&format!(
        "|localizations:{localization_total}|drifts:{}|registration:{}|coloc:{}|mask:{:?}:{:.4}:{}",
        patch.drifts.is_some(),
        patch
            .registration
            .as_ref()
            .map_or(0, |registration| registration.warps().len()),
        patch.coloc.is_some(),
        patch.mask,
        patch.mask_radius,
        patch.mask_filter.is_some(),
    ));
    text
}

pub(super) fn capture(
    scene: &Scene,
    replay: &Replay,
    from: Position,
    to: Position,
    localization_records: &[LocalizationRecord],
    localization_start: usize,
) -> StepPatch {
    let mut patch = StepPatch::new(project_position(from), project_position(to), String::new());
    patch.mask = scene.mask.map(ObjectSetId::raw);
    patch.mask_radius = scene.mask_radius;
    patch.mask_filter = scene.mask_filter;
    patch.localizations = localization_records[localization_start..].to_vec();
    let track_only = matches!(from, Position::Track { .. })
        && matches!(to, Position::Enter { cursor } if cursor == from.cursor() + 1);
    if track_only {
        if let Some(set) = from.track()
            && let Some(state) = scene.object_state(set)
        {
            patch.tracks.push(TrackPatch {
                set: set.raw(),
                tracks: state.tracks().cloned(),
            });
        }
    } else {
        let start = from.cursor();
        let end = match to {
            Position::Enter { cursor } => cursor,
            Position::Track { cursor, .. } => cursor + 1,
        }
        .min(replay.steps_len());
        let mut full_sets: Vec<ObjectSetId> = Vec::new();
        let mut add_set = |id: ObjectSetId| {
            if !full_sets.contains(&id) {
                full_sets.push(id);
            }
        };
        for index in start..end {
            let step = replay.step_at(index);
            match step {
                Step::Drift { .. } => patch.drifts = Some(scene.drifts().clone()),
                Step::Register { .. } => patch.registration = Some(scene.registration().clone()),
                Step::Detect { .. } | Step::Coloc { .. } => {
                    patch.coloc = Some(scene.coloc.state());
                }
                Step::Localize { set, .. } => {
                    if let Some(state) = scene.object_state(*set)
                        && let Some(source) = state.localization()
                    {
                        patch.localization_sources.push((set.raw(), source.clone()));
                    }
                }
                _ => {}
            }
            if !matches!(step, Step::Localize { .. }) {
                for set in step.touched_sets() {
                    add_set(set);
                }
            }
        }
        if let Some(set) = to.track() {
            add_set(set);
        }
        for set in full_sets {
            if let Some(state) = scene.object_state(set) {
                patch.sets.push(state);
            }
        }
    }
    patch.summary = summary(&patch, localization_records.len());
    patch
}

pub(super) fn record(
    stages: &mut Stages,
    scene: &Scene,
    replay: &Replay,
    from: Position,
    to: Position,
    localization_records: &[LocalizationRecord],
    localization_start: &mut usize,
) -> Result<(), Fault> {
    let patch = capture(
        scene,
        replay,
        from,
        to,
        localization_records,
        *localization_start,
    );
    let directory = stages.directory().join("steps");
    std::fs::create_dir_all(&directory).map_err(|error| Fault::Create {
        path: directory.display().to_string(),
        detail: error.to_string(),
    })?;
    let path = directory.join(file_name(to));
    grana_project::write_patch(&path, &patch).map_err(|error| Fault::Write {
        path: path.display().to_string(),
        detail: error.to_string(),
    })?;
    stages.record_value(&key(to), Some(&patch.summary), &[path])?;
    *localization_start = localization_records.len();
    Ok(())
}

pub(super) fn restore(
    stages: &mut Stages,
    scene: &mut Scene,
    store: Arc<SpillStore>,
    cancel: &Cancel,
    steps_len: usize,
    localization_records: &mut Vec<LocalizationRecord>,
) -> Result<(Position, usize), Fault> {
    let mut position = Position::Enter { cursor: 0 };
    let mut resumed = 0usize;
    let mut keep = HashSet::new();
    for (key, value, files) in stages.step_records() {
        let Some(file) = files.first() else {
            break;
        };
        let path: PathBuf = stages.directory().join(file);
        let patch = match grana_project::read_patch(&path, Arc::clone(&store), cancel) {
            Ok(patch) => patch,
            Err(_) => break,
        };
        let from = pipeline_position(patch.from);
        let to = pipeline_position(patch.to);
        let total = localization_records.len() + patch.localizations.len();
        let expected = summary(&patch, total);
        if from != position
            || to == from
            || to.cursor() < from.cursor()
            || to.cursor() >= steps_len
            || patch.summary != expected
            || value.as_deref() != Some(expected.as_str())
        {
            break;
        }
        apply(scene, patch, localization_records)?;
        position = to;
        resumed += 1;
        keep.insert(key);
    }
    stages.retain_step_records(&keep)?;
    Ok((position, resumed))
}

fn apply(
    scene: &mut Scene,
    patch: StepPatch,
    localization_records: &mut Vec<LocalizationRecord>,
) -> Result<(), Fault> {
    let fail = |detail: String| {
        Fault::external(format!(
            "failed to restore the analysis step checkpoint: {detail}"
        ))
    };
    let set_id = |raw: u64| {
        ObjectSetId::from_raw(raw).ok_or_else(|| fail(format!("invalid object set id {raw}")))
    };
    let StepPatch {
        from: _,
        to: _,
        summary: _,
        sets,
        tracks,
        localization_sources,
        localizations,
        drifts,
        registration,
        coloc,
        distance_profiles,
        profiles,
        mask,
        mask_radius,
        mask_filter,
    } = patch;
    for set in &sets {
        let id = set_id(set.id())?;
        if scene.object_state(id).is_none() {
            return Err(fail(format!("the object set {} is missing", set.id())));
        }
    }
    for track in &tracks {
        let id = set_id(track.set)?;
        if scene.object_state(id).is_none() {
            return Err(fail(format!("the object set {} is missing", track.set)));
        }
    }
    for (raw, _) in &localization_sources {
        let id = set_id(*raw)?;
        if scene.object_state(id).is_none() {
            return Err(fail(format!("the object set {raw} is missing")));
        }
    }
    if let Some(drifts) = drifts {
        scene
            .set_drifts(drifts)
            .map_err(|fault| fail(fault.to_string()))?;
    }
    if let Some(registration) = registration {
        scene
            .set_registration(registration)
            .map_err(|fault| fail(fault.to_string()))?;
    }
    for set in sets {
        let id = set_id(set.id())?;
        let expected = set_counts(&set);
        if !scene
            .restore_object(set)
            .map_err(|fault| fail(fault.to_string()))?
        {
            return Err(fail(format!("the object set {} is missing", id.raw())));
        }
        let restored = scene
            .object_state(id)
            .ok_or_else(|| fail(format!("the object set {} is missing", id.raw())))?;
        if set_counts(&restored) != expected {
            return Err(fail(format!(
                "the object set {} does not match its checkpoint summary",
                id.raw()
            )));
        }
    }
    for track in tracks {
        let id = set_id(track.set)?;
        let expected = track.tracks.as_ref().map_or(0, grana_object::TrackSet::len);
        if !scene
            .restore_tracks(id, track.tracks)
            .map_err(|fault| fail(fault.to_string()))?
        {
            return Err(fail(format!("the object set {} is missing", track.set)));
        }
        let restored = scene
            .object_state(id)
            .and_then(|state| state.tracks().map(grana_object::TrackSet::len))
            .unwrap_or(0);
        if restored != expected {
            return Err(fail(format!(
                "the object set {} tracks do not match their checkpoint summary",
                track.set
            )));
        }
    }
    for (raw, source) in localization_sources {
        let id = set_id(raw)?;
        if !scene.set_localization(id, source) {
            return Err(fail(format!(
                "the object set {raw} rejects its localization source"
            )));
        }
    }
    scene.set_mask(mask.and_then(ObjectSetId::from_raw));
    scene.set_mask_radius(mask_radius);
    scene.set_mask_filter(mask_filter);
    if let Some(coloc) = coloc {
        scene.restore_coloc(coloc);
    }
    if let Some(profiles) = profiles {
        scene.profiles.restore(profiles);
    }
    if let Some(distance) = distance_profiles {
        scene.distance_profiles.restore(distance);
    }
    localization_records.extend(localizations);
    Ok(())
}
