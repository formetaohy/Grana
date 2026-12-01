use super::signature::{SceneSummary, ShadowKeys, ShadowVolume, digest};
use super::view::View;
use super::*;
use crate::brick::BrickTable;
use crate::frame::Ladder;
use crate::planner::volume_dispatch;
use crate::schema::Versions;
use crate::table::SceneTable;
use crate::window::Window;

pub(super) struct Tables<'a> {
    pub(super) bricks: &'a mut [Option<BrickTable>],
    pub(super) pyramid: &'a Pyramid,
    pub(super) window: Window,
    pub(super) atlas: &'a Atlas,
    pub(super) arena: &'a BrickArena,
    pub(super) upload: &'a mut crate::upload::Upload,
    pub(super) time: u32,
    pub(super) content: u32,
}

pub(super) fn prepare(tables: Tables<'_>) {
    let Tables {
        bricks,
        pyramid,
        window,
        atlas,
        arena,
        upload,
        time,
        content,
    } = tables;
    for level in window.levels() {
        ensure_brick(
            bricks,
            pyramid.level(level),
            level,
            atlas.slot_grid(),
            arena,
        );
        let table = bricks[level].as_mut().expect("the brick table exists");
        if table.time() != Some(time) || table.content() != content {
            table.rebase(upload, time, content, atlas, arena);
        }
    }
}

pub(super) fn ladder<'a>(bricks: &'a [Option<BrickTable>], window: Window) -> Ladder<'a> {
    assert!(
        window.levels().all(|level| bricks[level].is_some()),
        "every level of the window carries a brick table"
    );
    Ladder { window, bricks }
}

pub(super) fn table(bricks: &[Option<BrickTable>], window: Window) -> &BrickTable {
    bricks[window.target]
        .as_ref()
        .expect("the target level carries a brick table")
}

pub(super) fn schedule(
    planner: &mut Planner,
    queue: &Queue,
    camera: &Camera,
    pyramid: &Pyramid,
    bricks: &[Option<BrickTable>],
    window: Window,
    time: u32,
) {
    let table = table(bricks, window);
    let scale = bucket_scale(camera, table.bounds.0.to_array(), table.world.to_array());
    planner.plan.prepare(
        queue,
        Schedule {
            time,
            capacity: window.capacity.saturating_sub(window.reserves(pyramid)) as u32,
            dispatch: volume_dispatch(window, bricks),
            bucket_scale: scale,
        },
    );
}

pub(super) fn ray(
    camera: &Camera,
    table: &BrickTable,
    scale: f32,
    height: u32,
) -> Result<(f32, [u32; 4]), String> {
    let step = crate::frame::step_length(camera, table, scale);
    let bounds = crate::frame::sample_bounds(camera, table, step, scale, height)?;
    Ok((step, bounds))
}

pub(super) struct Frame<'a> {
    pub(super) camera: &'a Camera,
    pub(super) region: Region,
    pub(super) clip: Clip,
    pub(super) view: View,
    pub(super) time: u32,
    pub(super) ladder: Ladder<'a>,
    pub(super) scene: &'a SceneFrame<'a>,
    pub(super) ray: crate::frame::Ray,
    pub(super) space: ShadowSpace,
    pub(super) translucent: bool,
    pub(super) content: u32,
    pub(super) channels: &'a SceneTable,
    pub(super) oit: Option<&'a Oit>,
}

pub(super) fn data(frame: Frame<'_>) -> FrameData {
    let Frame {
        camera,
        region,
        clip,
        view,
        time,
        ladder,
        scene,
        ray,
        space,
        translucent,
        content,
        channels,
        oit,
    } = frame;
    let mut data = FrameData::new(
        VolumeView {
            camera,
            region,
            clip,
            aspect: view.aspect,
            height: view.height,
            time,
        },
        ladder,
        scene.shading,
        ray,
        space,
    );
    data.viewport = view.region.map(|value| value as f32);
    data.oit = [u32::from(translucent), 0, 0, 0];
    data.tag[3] = content;
    data.occupancy[0] = channels.threshold_floor();
    data.packs = channels.packs();
    if let Some(oit) = oit.filter(|_| translucent) {
        data.oit[1] = oit.layers();
        data.oit[2] = oit.next_epoch();
    }
    data
}

pub(super) struct ShadowFrame<'a> {
    pub(super) scene: &'a SceneFrame<'a>,
    pub(super) pyramid: &'a Pyramid,
    pub(super) window: Window,
    pub(super) versions: Versions,
    pub(super) summary: &'a mut Option<SceneSummary>,
    pub(super) channel: u64,
    pub(super) time: u32,
    pub(super) content: u32,
}

#[derive(Clone, Copy)]
pub(super) struct ShadowPlan {
    pub(super) space: ShadowSpace,
    pub(super) keys: ShadowKeys,
    pub(super) window: Window,
}

impl ShadowPlan {
    pub(super) fn volume(self) -> u64 {
        self.keys.volume()
    }

    pub(super) fn objects(self) -> u64 {
        self.keys.objects()
    }
}

pub(super) fn shadow(frame: ShadowFrame<'_>) -> ShadowPlan {
    let ShadowFrame {
        scene,
        pyramid,
        window,
        versions,
        summary,
        channel,
        time,
        content,
    } = frame;
    let finest = pyramid.level(0);
    let world = Vec3::from(finest.world_extent());
    let held = match *summary {
        Some(held) if held.holds(versions) => held,
        _ => {
            let held = SceneSummary::of(scene, world);
            *summary = Some(held);
            held
        }
    };
    let (low, high) = held.bounds();
    let space = ShadowSpace::new(scene.shading.light(), low, high);
    let layers = digest(&[
        versions.topology(),
        versions.classification(),
        held.visibility(),
    ]);
    let keys = ShadowKeys::of(
        layers,
        ShadowVolume {
            time,
            content,
            style: channel,
            window,
        },
        &space,
    );
    ShadowPlan {
        space,
        keys,
        window,
    }
}

mod residence;

pub(crate) use residence::{Adapt, Arrival, Poll, Residence};
