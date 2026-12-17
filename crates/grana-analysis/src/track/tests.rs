use grana_object::{Link, ObjectId, TrackDetection, TrackEvents, TrackParams, TrackSet};
use grana_sync::Cancel;
use grana_volume::{Reach, Spacing};

use super::TrackLinker;

fn detection(id: u32, x: f32, radius: f32) -> TrackDetection {
    TrackDetection::new(ObjectId::new(id), [x, 0.0, 0.0], [radius; 3])
}

fn params(max_step: f32, max_gap: u32, division: bool, merge: bool, range: f32) -> TrackParams {
    TrackParams::new(
        Reach::uniform(max_step),
        max_gap,
        TrackEvents::new(
            division,
            Reach::uniform(range),
            merge,
            Reach::uniform(range),
            0.3,
        ),
    )
}

fn link(frames: &[Vec<TrackDetection>], params: TrackParams) -> TrackSet {
    let slices = frames.iter().map(Vec::as_slice).collect::<Vec<_>>();
    let linker = TrackLinker::new(params, Spacing::new(1.0, 1.0, 1.0));
    let cancel = Cancel::new();
    let mut progress = |_, _| {};
    linker
        .link(&slices, 1.0, &cancel, &mut progress)
        .expect("the tracker finishes")
}

fn track_ids(set: &TrackSet) -> Vec<Vec<u32>> {
    let mut held = set
        .tracks()
        .iter()
        .map(|track| {
            track
                .nodes()
                .iter()
                .map(|node| node.id().raw())
                .collect::<Vec<_>>()
        })
        .collect::<Vec<_>>();
    held.sort();
    held
}

#[test]
fn occlusion_reconnects_across_a_missing_frame() {
    let frames = vec![
        vec![detection(1, 0.0, 3.0)],
        Vec::new(),
        vec![detection(2, 4.0, 3.0)],
    ];
    let set = link(&frames, params(4.0, 1, false, false, 3.0));
    assert_eq!(set.tracks().len(), 2);
    assert_eq!(set.links().len(), 1);
    assert_eq!(set.links()[0].kind(), Link::Gap);
    assert_eq!(
        set.links()[0].parent(),
        set.track_at(0, ObjectId::new(1)).unwrap()
    );
    assert_eq!(
        set.links()[0].child(),
        set.track_at(2, ObjectId::new(2)).unwrap()
    );
}

#[test]
fn division_reconnects_after_an_occluded_frame() {
    let daughter = 3.0 * 2.0f32.powf(-1.0 / 3.0);
    let frames = vec![
        vec![detection(1, -4.0, 3.0)],
        vec![detection(2, -2.0, 3.0)],
        Vec::new(),
        vec![detection(3, -0.1, daughter), detection(4, 4.1, daughter)],
    ];
    let set = link(&frames, params(4.0, 1, true, false, 3.0));
    assert_eq!(set.divisions(), 1);
    assert_eq!(set.merges(), 0);
    assert_eq!(set.tracks().len(), 3);
    assert_eq!(
        set.links()
            .iter()
            .filter(|link| link.kind() == Link::Division)
            .count(),
        2
    );
    let parent = set.track_at(0, ObjectId::new(1)).unwrap();
    for daughter in [ObjectId::new(3), ObjectId::new(4)] {
        assert_eq!(set.parent(set.track_at(3, daughter).unwrap()), Some(parent));
    }
    assert_eq!(
        set.links()
            .iter()
            .filter(|link| link.parent() == parent)
            .count(),
        2
    );
}

#[test]
fn merge_reconnects_after_an_occluded_frame() {
    let target = 3.0 * 2.0f32.powf(1.0 / 3.0);
    let frames = vec![
        vec![detection(1, -3.0, 3.0), detection(2, 3.0, 3.0)],
        vec![detection(3, -2.5, 3.0), detection(4, 2.5, 3.0)],
        Vec::new(),
        vec![detection(5, 0.0, target)],
    ];
    let set = link(&frames, params(4.0, 1, false, true, 3.0));
    assert_eq!(set.merges(), 1);
    assert_eq!(set.divisions(), 0);
    assert_eq!(set.tracks().len(), 3);
    assert_eq!(
        set.links()
            .iter()
            .filter(|link| link.kind() == Link::Merge)
            .count(),
        2
    );
    let child = set.track_at(3, ObjectId::new(5)).unwrap();
    assert_eq!(
        set.links()
            .iter()
            .filter(|link| link.child() == child)
            .count(),
        2
    );
}

#[test]
fn crossing_tracks_keep_their_identities() {
    let frames = vec![
        vec![detection(1, -3.0, 2.0), detection(2, 3.0, 2.0)],
        vec![detection(3, -1.0, 2.0), detection(4, 1.0, 2.0)],
        vec![detection(5, 1.0, 2.0), detection(6, -1.0, 2.0)],
    ];
    let set = link(&frames, params(4.0, 1, false, false, 3.0));
    assert_eq!(set.tracks().len(), 2);
    assert_eq!(set.links().len(), 0);
    assert_eq!(track_ids(&set), vec![vec![1, 3, 5], vec![2, 4, 6]]);
}

#[test]
fn dense_linear_tracks_link_every_node() {
    let frames = (0..30u32)
        .map(|frame| {
            (0..12u32)
                .map(|index| {
                    let x = -33.0 + index as f32 * 6.0 + frame as f32 * 0.5;
                    detection(index + 1, x, 2.0)
                })
                .collect::<Vec<_>>()
        })
        .collect::<Vec<_>>();
    let set = link(&frames, params(4.0, 1, true, true, 3.0));
    assert_eq!(set.tracks().len(), 12);
    assert_eq!(set.links().len(), 0);
    assert!(set.tracks().iter().all(|track| track.nodes().len() == 30));
    assert_eq!(set.divisions(), 0);
    assert_eq!(set.merges(), 0);
}

#[test]
fn cancelled_tracking_stops_without_result() {
    let frames = [vec![detection(1, 0.0, 3.0)], vec![detection(2, 1.0, 3.0)]];
    let slices = frames.iter().map(Vec::as_slice).collect::<Vec<_>>();
    let linker = TrackLinker::new(params(4.0, 1, true, true, 3.0), Spacing::new(1.0, 1.0, 1.0));
    let cancel = Cancel::new();
    cancel.trigger();
    let mut progress = |_, _| {};
    assert!(linker.link(&slices, 1.0, &cancel, &mut progress).is_none());
}
