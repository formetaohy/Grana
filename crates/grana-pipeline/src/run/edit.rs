use std::sync::Arc;

use grana_object::{ObjectIdSource, SurfaceEdit, SurfaceSet};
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
    for (frame, edits) in grouped(edits) {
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

fn grouped(edits: &[SurfaceEdit]) -> Vec<(u32, Vec<&SurfaceEdit>)> {
    let mut frames: Vec<(u32, Vec<&SurfaceEdit>)> = Vec::new();
    for edit in edits {
        match frames.iter_mut().find(|(frame, _)| *frame == edit.frame()) {
            Some((_, held)) => held.push(edit),
            None => frames.push((edit.frame(), vec![edit])),
        }
    }
    frames.sort_unstable_by_key(|(frame, _)| *frame);
    frames
}
