use glam::{Vec2, Vec3};
use grana_display::{Camera, Flight, Slice};
use grana_scene::{ObjectSetId, Scene};

use crate::panes::Panes;
use crate::state::Workspace;

const OBJECT_FILL: f32 = 2.4;
const TRACK_FILL: f32 = 4.0;

pub fn fit_camera(scene: &Scene, camera: &mut Camera, aspect: f32) {
    let Some((axis, index, _, _)) = slice_position(scene, camera) else {
        camera.fit(scene.dataset.world_size(), aspect);
        return;
    };
    let level = scene.dataset.pyramid().level(0);
    let frame = level.slice_frame(axis);
    camera.fit_slice(
        Vec3::from(level.slice_center(axis, index)),
        frame.half_width(),
        frame.half_height(),
        aspect,
    );
}

pub fn enter_slice(scene: &Scene, camera: &mut Camera, axis: usize, aspect: f32) {
    let level = scene.dataset.pyramid().level(0);
    let frame = level.slice_frame(axis);
    let kept = camera.slice().filter(|slice| slice.axis() == axis);
    let index = if kept.is_some() {
        level.slice_index(axis, camera.pivot().to_array())
    } else {
        frame.count() / 2
    };
    let center = Vec3::from(level.slice_center(axis, index));
    let previous = camera.pivot();
    let offset = kept.map_or(Vec3::ZERO, |slice| in_plane(previous, center, slice));
    camera.set_slice(Slice::new(axis, frame.right(), frame.up(), frame.step()));
    camera.fit_slice(
        center + offset,
        frame.half_width(),
        frame.half_height(),
        aspect,
    );
}

pub(crate) fn set_slice_depth(scene: &Scene, camera: &mut Camera, at: f32) {
    let Some(slice) = camera.slice() else {
        return;
    };
    let level = scene.dataset.pyramid().level(0);
    let frame = level.slice_frame(slice.axis());
    let last = frame.count().saturating_sub(1);
    if last == 0 {
        return;
    }
    let index = (at.clamp(0.0, 1.0) * last as f32).round() as u32;
    let center = Vec3::from(level.slice_center(slice.axis(), index));
    camera.place_slice(center + in_plane(camera.pivot(), center, slice));
}

pub fn slice_step(scene: &Scene, camera: &mut Camera, steps: i32) {
    let Some(slice) = camera.slice() else {
        return;
    };
    let level = scene.dataset.pyramid().level(0);
    let last = level.slice_frame(slice.axis()).count().saturating_sub(1);
    if last == 0 {
        return;
    }
    let index =
        level.slice_index(slice.axis(), camera.pivot().to_array()) as i64 + i64::from(steps);
    let index = index.clamp(0, i64::from(last)) as u32;
    let center = Vec3::from(level.slice_center(slice.axis(), index));
    camera.place_slice(center + in_plane(camera.pivot(), center, slice));
}

pub(crate) fn slice_position(scene: &Scene, camera: &Camera) -> Option<(usize, u32, u32, f32)> {
    let slice = camera.slice()?;
    let level = scene.dataset.pyramid().level(0);
    let frame = level.slice_frame(slice.axis());
    let index = level.slice_index(slice.axis(), camera.pivot().to_array());
    let last = frame.count().saturating_sub(1);
    let at = if last == 0 {
        0.0
    } else {
        index as f32 / last as f32
    };
    Some((slice.axis(), index, frame.count(), at))
}

pub fn place_slice_at(scene: &Scene, camera: &mut Camera, point: Vec3) {
    let Some(slice) = camera.slice() else {
        return;
    };
    let level = scene.dataset.pyramid().level(0);
    let index = level.slice_index(slice.axis(), point.to_array());
    let center = Vec3::from(level.slice_center(slice.axis(), index));
    camera.place_slice(center + in_plane(camera.pivot(), center, slice));
}

pub fn ortho_slices(scene: &Scene, panes: &Panes) -> Vec<(usize, u32)> {
    panes
        .iter_active()
        .filter_map(|(_, pane)| {
            let slice = pane.camera().slice()?;
            let canonical = pane.ortho()?;
            (canonical == slice.axis()).then(|| {
                let level = scene.dataset.pyramid().level(0);
                let index = level.slice_index(canonical, pane.camera().pivot().to_array());
                (canonical, index)
            })
        })
        .collect()
}

pub fn crosshair_lines(scene: &Scene, panes: &Panes, pane: usize) -> Vec<grana_figure::CrossLine> {
    let target = panes.pane(pane);
    let Some(slice) = target.camera().slice() else {
        return Vec::new();
    };
    if target.ortho() != Some(slice.axis()) {
        return Vec::new();
    }
    let rect = target.stage().viewport();
    if rect.width() <= 0.0 || rect.height() <= 0.0 {
        return Vec::new();
    }
    let slices = ortho_slices(scene, panes);
    let Some(&viewing) = slices.iter().find(|&&(axis, _)| axis == slice.axis()) else {
        return Vec::new();
    };
    let level = scene.dataset.pyramid().level(0);
    let projection = view_projection(target.camera(), rect, scene);
    grana_figure::cross_lines(level, viewing, &slices, projection, rect)
}

fn view_projection(camera: &Camera, rect: grana_ui::Rect, scene: &Scene) -> glam::Mat4 {
    let world = scene.dataset.world_size();
    camera.view_projection(rect.width() / rect.height().max(1.0), 0.5 * world.length())
}

pub fn section_frames(
    scene: &Scene,
    panes: &Panes,
    pane: usize,
) -> Vec<(usize, Vec<(Vec2, Vec2)>)> {
    let target = panes.pane(pane);
    if target.ortho().is_some() {
        return Vec::new();
    }
    let rect = target.stage().viewport();
    if rect.width() <= 0.0 || rect.height() <= 0.0 {
        return Vec::new();
    }
    let level = scene.dataset.pyramid().level(0);
    let projection = view_projection(target.camera(), rect, scene);
    ortho_slices(scene, panes)
        .into_iter()
        .map(|(axis, index)| {
            (
                axis,
                grana_figure::section_frame(level, axis, index, projection, rect),
            )
        })
        .collect()
}

fn in_plane(pivot: Vec3, center: Vec3, slice: Slice) -> Vec3 {
    let offset = pivot - center;
    slice.right() * offset.dot(slice.right()) + slice.up() * offset.dot(slice.up())
}

pub(crate) fn focus_observation(
    scene: &Scene,
    set: ObjectSetId,
    observation: grana_measure::Observation,
    pane: usize,
    camera: &mut Camera,
    workspace: &mut Workspace,
) {
    let Some((pivot, radius)) = observation_position(scene, set, observation, scene.time()) else {
        workspace.flight = None;
        return;
    };
    let mut target = camera.state();
    let radius = radius.max(2.0 * scene.dataset.voxel_size().max_element());
    let fill = match observation.track() {
        Some(_) => TRACK_FILL,
        None => OBJECT_FILL,
    };
    target.distance = (radius * fill / (target.fov_y * 0.5).tan()).max(1.0e-4);
    target.focus = target.distance;
    target.pivot = match camera.slice() {
        Some(slice) => {
            let centre = Vec3::from(pivot);
            (centre - slice.normal() * slice.normal().dot(centre - camera.pivot())).to_array()
        }
        None => pivot,
    };
    workspace.flight =
        Flight::new(camera.state(), target).map(|flight| (pane, flight, std::time::Instant::now()));
}

pub(crate) fn focus_object(
    scene: &Scene,
    set: ObjectSetId,
    time: u32,
    object: grana_object::ObjectId,
    pane: usize,
    camera: &mut Camera,
    workspace: &mut Workspace,
) {
    let Some(holder) = scene.objects.get(set) else {
        workspace.flight = None;
        return;
    };
    let Some(frame) = holder.frame_shared(time).ok().flatten() else {
        workspace.flight = None;
        return;
    };
    let Some(index) = frame.index_of(object) else {
        workspace.flight = None;
        return;
    };
    let Some(anchor) = frame.anchors().get(index).copied() else {
        workspace.flight = None;
        return;
    };
    let radius = (Vec3::from(anchor.bounds().max()).distance(Vec3::from(anchor.bounds().min()))
        * 0.5)
        .max(2.0 * scene.dataset.voxel_size().max_element());
    let mut target = camera.state();
    target.distance = (radius * OBJECT_FILL / (target.fov_y * 0.5).tan()).max(1.0e-4);
    target.focus = target.distance;
    let pivot = anchor.position();
    target.pivot = match camera.slice() {
        Some(slice) => {
            let centre = Vec3::from(pivot);
            (centre - slice.normal() * slice.normal().dot(centre - camera.pivot())).to_array()
        }
        None => pivot,
    };
    workspace.flight =
        Flight::new(camera.state(), target).map(|flight| (pane, flight, std::time::Instant::now()));
}

pub(crate) fn observation_position(
    scene: &Scene,
    set: ObjectSetId,
    observation: grana_measure::Observation,
    fallback_time: u32,
) -> Option<([f32; 3], f32)> {
    let object_set = scene.objects.get(set)?;
    let time = observation.time().unwrap_or(fallback_time);
    if let Some(object) = observation.object() {
        let frame = object_set.frame_shared(time).ok()??;
        let index = frame.index_of(object)?;
        let anchor = frame.anchors().get(index).copied()?;
        let radius =
            Vec3::from(anchor.bounds().max()).distance(Vec3::from(anchor.bounds().min())) * 0.5;
        let radius = radius.max(1.0e-3);
        return Some((anchor.position(), radius));
    }
    if let Some(track) = observation.track() {
        let nodes = object_set.tracks()?.set().track(track)?.nodes();
        let node = nodes
            .iter()
            .find(|node| node.time() == time)
            .unwrap_or(&nodes[nodes.len() / 2]);
        let span =
            Vec3::from(nodes.first()?.centroid()).distance(Vec3::from(nodes.last()?.centroid()));
        let radius = (0.5 * span).max(4.0 * scene.dataset.voxel_size().max_element());
        return Some((node.centroid(), radius));
    }
    None
}
