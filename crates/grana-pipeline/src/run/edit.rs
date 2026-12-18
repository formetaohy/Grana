use std::sync::Arc;

use grana_object::{
    FilamentEdit, FilamentSet, IntensityTable, ObjectIdSource, ObjectIds, SpineEdit, Spot,
    SpotEdit, SpotSet, SurfaceEdit, SurfaceSet,
};
use grana_scene::{ObjectFrame, ObjectSource};
use grana_store::SpillStore;
use grana_volume::Spacing;

pub fn edit(
    source: &ObjectSource,
    edits: &[SurfaceEdit],
    voxel: Spacing,
    store: Option<&Arc<SpillStore>>,
    ids: &ObjectIdSource,
) -> Result<Vec<crate::run::EditedFrame>, grana_i18n::Fault> {
    let mut edited = Vec::new();
    for (frame, edits) in grouped(edits, SurfaceEdit::frame) {
        if frame >= source.frames() {
            return Err(grana_i18n::Fault::EditFrame { frame });
        }
        let Some(current) = source.frame(frame)? else {
            return Err(grana_i18n::Fault::EditNoObjects { frame });
        };
        let ObjectFrame::Surfaces(set) = current.as_ref() else {
            return Err(grana_i18n::Fault::SurfaceMergeOnly);
        };
        let mut next: Option<SurfaceSet> = None;
        for edit in edits {
            let base = next.as_ref().unwrap_or(set);
            next = Some(grana_analysis::apply(base, edit, voxel, store)?);
        }
        edited.push((
            frame,
            next.map(|set| Arc::new(ObjectFrame::Surfaces(set).committed(ids))),
        ));
    }
    Ok(edited)
}

pub fn filament_edit(
    source: &ObjectSource,
    edits: &[FilamentEdit],
    level: usize,
    measured: usize,
    voxel: Spacing,
    ids: &ObjectIdSource,
) -> Result<Vec<crate::run::EditedFrame>, grana_i18n::Fault> {
    let mut edited = Vec::new();
    for (frame, edits) in grouped(edits, FilamentEdit::frame) {
        if frame >= source.frames() {
            return Err(grana_i18n::Fault::EditFrame { frame });
        }
        let current = source.frame(frame)?;
        if let Some(current) = current.as_ref()
            && !matches!(current.as_ref(), ObjectFrame::Filaments(_))
        {
            return Err(grana_i18n::Fault::FilamentEditKindOnly);
        }
        let mut next: Option<FilamentSet> = None;
        for edit in edits {
            let base = match next.take() {
                Some(set) => set,
                None => match current.as_ref() {
                    Some(current) => {
                        let ObjectFrame::Filaments(set) = current.as_ref() else {
                            unreachable!("the filament frame was checked above");
                        };
                        set.clone()
                    }
                    None if edit.kind().drawing() && edit.object().is_none() => FilamentSet::new(
                        level,
                        ObjectIds::empty(),
                        grana_geometry::Mesh::new(Vec::new(), Vec::new()),
                        Vec::new(),
                        Vec::new(),
                        IntensityTable::empty(measured),
                    ),
                    None if edit.kind().drawing() => {
                        return Err(grana_i18n::Fault::FilamentEditMissing {
                            time: frame,
                            filaments: 0,
                        });
                    }
                    None => return Err(grana_i18n::Fault::EditNoObjects { frame }),
                },
            };
            next = Some(grana_analysis::apply_filament(&base, edit, voxel)?);
        }
        edited.push((
            frame,
            next.map(|set| Arc::new(ObjectFrame::Filaments(set).committed(ids))),
        ));
    }
    Ok(edited)
}

pub fn spine_edit(
    source: &ObjectSource,
    edits: &[SpineEdit],
    voxel: Spacing,
    ids: &ObjectIdSource,
) -> Result<Vec<crate::run::EditedFrame>, grana_i18n::Fault> {
    let mut edited = Vec::new();
    for frame in 0..source.frames() {
        let Some(current) = source.frame(frame)? else {
            edited.push((frame, None));
            continue;
        };
        let ObjectFrame::Filaments(filaments) = current.as_ref() else {
            return Err(grana_i18n::Fault::SpineSourceOnly);
        };
        let mut next = grana_analysis::detect_spines(filaments);
        for edit in edits.iter().filter(|edit| edit.frame() == frame) {
            next = grana_analysis::apply_spine_edit(&next, edit, voxel)?;
        }
        let committed = Arc::new(ObjectFrame::Spines(next).committed(ids));
        edited.push((frame, Some(committed)));
    }
    Ok(edited)
}

pub fn spot_edit(
    source: &ObjectSource,
    edits: &[SpotEdit],
    level: usize,
    measured: usize,
    voxel: Spacing,
    ids: &ObjectIdSource,
) -> Result<Vec<crate::run::EditedFrame>, grana_i18n::Fault> {
    let mut edited = Vec::new();
    for (frame, frame_edits) in grouped(edits, SpotEdit::frame) {
        if frame >= source.frames() {
            return Err(grana_i18n::Fault::EditFrame { frame });
        }
        let current = source.frame(frame)?;
        let mut next = match current.as_ref() {
            Some(frame) => match frame.as_ref() {
                ObjectFrame::Spots(spots) => Some((**spots).clone()),
                ObjectFrame::Surfaces(_)
                | ObjectFrame::Filaments(_)
                | ObjectFrame::Cells(_)
                | ObjectFrame::Spines(_) => return Err(grana_i18n::Fault::SpotEditKindOnly),
            },
            None => None,
        };
        for edit in frame_edits {
            let base = match next.take() {
                Some(set) => set,
                None if edit.kind() == grana_object::SpotEditKind::Add => SpotSet::new(
                    level,
                    ObjectIds::empty(),
                    Vec::<Spot>::new(),
                    IntensityTable::empty(measured),
                ),
                None => {
                    return Err(grana_i18n::Fault::SpotEditMissing {
                        time: frame,
                        spots: 0,
                    });
                }
            };
            next = Some(grana_analysis::apply_spot_edit(&base, edit, voxel)?);
        }
        if let Some(set) = next {
            let committed = Arc::new(ObjectFrame::Spots(Arc::new(set)).committed(ids));
            edited.push((frame, Some(committed)));
        }
    }
    Ok(edited)
}

fn grouped<'a, T: 'a>(edits: &'a [T], frame: impl Fn(&T) -> u32) -> Vec<(u32, Vec<&'a T>)> {
    let mut frames: Vec<(u32, Vec<&T>)> = Vec::new();
    for edit in edits {
        let at = frame(edit);
        match frames.iter_mut().find(|(held, _)| *held == at) {
            Some((_, held)) => held.push(edit),
            None => frames.push((at, vec![edit])),
        }
    }
    frames.sort_unstable_by_key(|(frame, _)| *frame);
    frames
}

#[cfg(test)]
mod tests {
    use super::*;
    use grana_scene::{Dataset, ObjectKind, Scene};
    use grana_volume::{
        Calibration, ChannelInfo, Extent, Intensity, Level, Pyramid, Spacing, Statistics,
        VoxelFormat,
    };

    #[test]
    fn filament_draw_creates_frames_from_a_blank_source() {
        let level = Level::new(Extent::new(16, 16, 4), Spacing::new(1.0, 1.0, 1.0));
        let channel = ChannelInfo::new(
            "Channel 1",
            [1.0, 0.0, 0.0],
            Statistics::of(Intensity::new(0.0, 1.0), 2),
            VoxelFormat::U8,
        );
        let pyramid = Pyramid::new(
            vec![level],
            1,
            vec![channel],
            1,
            1.0,
            Calibration::Uncalibrated,
        );
        let mut scene = Scene::new(Dataset::synthetic("synthetic", pyramid));
        let source = scene.add_object(ObjectKind::Filaments, 0);
        let edit = FilamentEdit::draw(
            0,
            vec![[-1.0, 0.0, 0.0], [0.0, 0.0, 0.0], [1.0, 0.0, 0.0]],
            0.5,
        )
        .unwrap();
        let derived = scene
            .edited_filament_object(source, "edited", vec![edit])
            .unwrap()
            .unwrap();
        let object = scene.objects.get(derived).unwrap();
        let source_frames = scene.objects.get(source).unwrap().source();
        let ids = object.id_source();
        let frames = filament_edit(
            &source_frames,
            object.provenance().filament_edits(),
            0,
            1,
            Spacing::new(1.0, 1.0, 1.0),
            &ids,
        )
        .unwrap();
        assert_eq!(frames.len(), 1);
        let frame = frames[0].1.as_ref().unwrap();
        let ObjectFrame::Filaments(set) = frame.as_ref() else {
            panic!("a drawn filament installs a filament frame");
        };
        assert_eq!(set.object_count(), 1);
        assert!(set.objects()[0].length() > 1.9);
    }
}
