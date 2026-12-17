use glam::{Vec2, Vec3};
use grana_editor::{AnnotationTool, GrabDrag, MaskBrush, PaintDrag, ToolDrag};
use grana_engine::Picked;
use grana_scene::{AnnotationId, ObjectFrame, ObjectSetId};
use grana_session::{Command, MaskMode, MaskTool, ObjectAnchor, Session};
use grana_ui::Button as UiButton;
use winit::window::CursorIcon;

use super::input::interface_cursor;
use super::{App, Surface, TOOL_CLICK_SLOP};

struct PaneInteraction {
    pane: usize,
    interaction: grana_editor::Interaction,
    hovered: Option<(AnnotationId, grana_figure::AnnotationPart)>,
    crosshair: u8,
}

impl App {
    pub(super) fn interact_viewport(&mut self) {
        if self.session.scene().is_none() {
            let cursor = self
                .surface
                .as_ref()
                .map(|surface| interface_cursor(surface.ui.cursor()));
            if let Some(cursor) = cursor {
                self.push_cursor(cursor);
            }
            return;
        }
        let interactions = {
            let App {
                surface,
                session,
                panes,
                workspace,
                annotation_placement,
                ..
            } = self;
            let Some(surface) = surface.as_mut() else {
                return;
            };
            let tool = workspace.annotation_tool.filter(|_| {
                workspace.seed.is_none() && workspace.mask.is_none() && workspace.pixel.is_none()
            });
            let paint = workspace.mask.is_some() || workspace.pixel.is_some();
            let blocked = surface.ui.pointer_over_chrome()
                || surface.ui.pointer_over_widget()
                || surface.ui.pointer_captured();
            let pressed = surface.ui.input().button(UiButton::Primary).pressed
                || surface.ui.input().button(UiButton::Secondary).pressed
                || surface.ui.input().button(UiButton::Middle).pressed;
            if (pressed || surface.ui.input().wheel().y != 0.0) && !blocked {
                let pointer = surface.ui.input().position();
                if let Some(pane) = panes.at(pointer) {
                    panes.set_focus(pane);
                }
            }
            let crosshairs: Vec<u8> = panes
                .iter_active()
                .map(|(index, pane)| {
                    if blocked
                        || tool.is_some()
                        || workspace.seed.is_some()
                        || workspace.mask.is_some()
                        || workspace.pixel.is_some()
                        || !panes.gallery()
                        || pane.camera().slice().is_none()
                    {
                        return 0;
                    }
                    let pointer = surface.ui.input().position();
                    if !pane.stage().contains(pointer) {
                        return 0;
                    }
                    let Some(scene) = session.scene() else {
                        return 0;
                    };
                    grana_figure::hit(&grana_editor::crosshair_lines(scene, panes, index), pointer)
                })
                .collect();
            let mut interactions = Vec::new();
            for (index, pane) in panes.iter_active_mut() {
                if !pane.stage().laid_out() {
                    continue;
                }
                let hovered = (!blocked
                    && tool.is_none()
                    && workspace.seed.is_none()
                    && workspace.pixel.is_none())
                .then(|| annotation_hit(surface, session, pane, annotation_placement, index))
                .flatten();
                let grabbed = hovered.is_some() && pressed;
                let crosshair = crosshairs.get(index).copied().unwrap_or(0);
                let (stage, camera) = pane.interact();
                let interaction = stage.input(
                    &mut surface.ui,
                    camera,
                    grana_editor::Intent {
                        tool,
                        paint,
                        grabbed,
                        crosshair: crosshair != 0,
                    },
                );
                if interaction.camera {
                    if let Some(scene) = session.scene() {
                        camera.clamp_focus(0.5 * scene.dataset.world_size());
                    }
                    surface.window.request_redraw();
                }
                if let Some(steps) = interaction.slice
                    && let Some(scene) = session.scene()
                {
                    grana_editor::slice_step(scene, camera, steps);
                    surface.window.request_redraw();
                }
                interactions.push(PaneInteraction {
                    pane: index,
                    interaction,
                    hovered,
                    crosshair,
                });
            }
            let mut cursor = interactions
                .iter()
                .find(|held| held.interaction.grab.is_some())
                .map(|_| CursorIcon::Grabbing);
            if cursor.is_none() {
                cursor = interactions
                    .iter()
                    .find(|held| {
                        held.hovered.is_some()
                            || held.crosshair != 0
                            || held.interaction.cross.is_some()
                    })
                    .map(|_| CursorIcon::Move);
            }
            let cursor = match (paint, workspace.seed.is_some(), tool.is_some(), cursor) {
                (true, _, _, _) | (_, true, _, _) | (_, _, true, _) => CursorIcon::Crosshair,
                (_, _, _, Some(icon)) => icon,
                _ => interface_cursor(surface.ui.cursor()),
            };
            (interactions, cursor)
        };
        let (interactions, cursor) = interactions;
        if interactions.iter().any(|held| {
            held.interaction.camera
                || held.interaction.slice.is_some()
                || held.interaction.cross.is_some()
        }) {
            self.camera_touched = true;
            self.workspace.flight = None;
        }
        self.push_cursor(cursor);
        for held in interactions {
            let PaneInteraction {
                pane,
                interaction,
                hovered,
                crosshair,
            } = held;
            if interaction.cancelled {
                self.mask_path.clear();
                self.workspace.annotation_drag = None;
                self.crosshair_drag = None;
                continue;
            }
            if let Some(cross) = interaction.cross {
                if self.crosshair_drag.is_none() {
                    self.crosshair_drag = (crosshair != 0).then_some((pane, crosshair));
                }
                self.drag_crosshair(pane, cross);
                self.request_redraw();
            } else if self.crosshair_drag.is_some_and(|(held, _)| held == pane) {
                self.crosshair_drag = None;
            }
            if let Some((id, part)) = hovered
                && interaction.grab.is_some()
                && self.workspace.annotation_drag.is_none()
            {
                self.workspace.annotation_drag = Some((id, part));
                self.apply(vec![Command::SelectAnnotation(Some(id))]);
            }
            if let Some(tool) = interaction.tool {
                self.use_tool(pane, tool);
            }
            if let Some(grab) = interaction.grab {
                self.drag_annotation(pane, grab);
            } else if self.workspace.annotation_drag.is_some() {
                self.workspace.annotation_drag = None;
            }
            if let Some(drag) = interaction.paint {
                if self.workspace.pixel.is_some() {
                    self.paint_pixel(pane, drag);
                } else {
                    self.paint_mask(pane, drag);
                }
            }
            if let Some(point) = interaction.pick {
                match self.workspace.seed {
                    Some(set) => self.place_seed(pane, set, point, interaction.modifiers.alt),
                    None => {
                        let toggle = interaction.modifiers.shift || interaction.modifiers.control;
                        self.pick(pane, point, toggle);
                    }
                }
                self.request_redraw();
            }
        }
    }

    pub(super) fn drag_crosshair(&mut self, pane: usize, drag: grana_editor::CrossDrag) {
        let Some((source, axes)) = self.crosshair_drag else {
            return;
        };
        if source != pane {
            return;
        }
        let Some(point) = self.annotation_point(pane, drag.position) else {
            if drag.finished {
                self.crosshair_drag = None;
            }
            return;
        };
        if drag.finished {
            self.crosshair_drag = None;
        }
        let Some(scene) = self.session.scene() else {
            return;
        };
        let targets = self
            .panes
            .iter_active()
            .filter(|(index, target)| {
                let canonical = target.ortho();
                *index != pane
                    && canonical.is_some_and(|axis| {
                        axes & (1 << axis) != 0
                            && target
                                .camera()
                                .slice()
                                .is_some_and(|slice| slice.axis() == axis)
                    })
            })
            .map(|(index, _)| index)
            .collect::<Vec<_>>();
        for index in targets {
            let camera = self.panes.pane_mut(index).camera_mut();
            grana_editor::place_slice_at(scene, camera, glam::Vec3::from(point));
        }
    }

    pub(super) fn use_tool(&mut self, pane: usize, drag: ToolDrag) {
        let Some(tool) = self.workspace.annotation_tool else {
            return;
        };
        match tool {
            AnnotationTool::Roi => self.draw_region(pane, drag),
            AnnotationTool::Point | AnnotationTool::Distance | AnnotationTool::Text => {
                if !drag.finished || (drag.position - drag.start).length() > TOOL_CLICK_SLOP {
                    return;
                }
                self.place_annotation(pane, tool, drag.position);
            }
        }
    }

    pub(super) fn draw_region(&mut self, pane: usize, drag: ToolDrag) {
        if !drag.finished {
            return;
        }
        if (drag.position - drag.start).length() <= TOOL_CLICK_SLOP {
            self.default_region(pane, drag.start);
            return;
        }
        let (Some(from), Some(to)) = (
            self.annotation_point(pane, drag.start),
            self.annotation_point(pane, drag.position),
        ) else {
            self.default_region(pane, drag.start);
            return;
        };
        let Some(scene) = self.session.scene() else {
            return;
        };
        let half = 0.5 * scene.dataset.world_size();
        let voxel = scene.dataset.voxel_size().min_element();
        let axes = self.region_axes();
        let from = Vec3::from(from);
        let to = Vec3::from(to);
        let centre = (0.5 * (from + to)).clamp(-half, half);
        let mut extent = (0.5 * (to - from).abs()).max(Vec3::splat(voxel));
        extent.z = self.region_depth(scene, axes[2]);
        self.apply(vec![Command::SetRegion(grana_volume::Region::new(
            centre, axes, extent,
        ))]);
    }

    pub(super) fn region_axes(&self) -> [Vec3; 3] {
        [Vec3::X, Vec3::Y, Vec3::Z]
    }

    pub(super) fn region_depth(&self, scene: &grana_scene::Scene, normal: Vec3) -> f32 {
        let world = scene.dataset.world_size();
        let voxel = scene.dataset.voxel_size().min_element();
        (0.5 * world.abs().dot(normal.abs())).max(voxel)
    }

    pub(super) fn default_region(&mut self, pane: usize, point: Vec2) {
        let Some(centre) = self.annotation_point(pane, point) else {
            return;
        };
        let Some(scene) = self.session.scene() else {
            return;
        };
        let half = 0.5 * scene.dataset.world_size();
        let voxel = scene.dataset.voxel_size();
        let axes = self.region_axes();
        let reach = (0.06 * half.min_element()).max(voxel.min_element());
        let extent = Vec3::new(reach, reach, self.region_depth(scene, axes[2]));
        let centre = Vec3::from(centre).clamp(-half, half);
        self.apply(vec![Command::SetRegion(grana_volume::Region::new(
            centre, axes, extent,
        ))]);
    }

    pub(super) fn drag_annotation(&mut self, pane: usize, drag: GrabDrag) {
        let Some((id, part)) = self.workspace.annotation_drag else {
            return;
        };
        if drag.finished {
            self.workspace.annotation_drag = None;
        }
        if drag.delta.length_squared() <= 0.0 {
            return;
        }
        let Some(offset) = self.annotation_offset(pane, id, drag.delta) else {
            return;
        };
        let Some(scene) = self.session.scene() else {
            return;
        };
        let Some(annotation) = scene.annotations.get(id) else {
            return;
        };
        let kind = annotation.kind();
        let next = match part {
            grana_figure::AnnotationPart::Anchor => {
                let at = (Vec3::from(kind.anchor()) + offset).to_array();
                (at.iter().all(|value| value.is_finite()) && kind.end() != Some(at))
                    .then(|| kind.with_anchor(at))
            }
            grana_figure::AnnotationPart::End => kind.end().and_then(|end| {
                let at = (Vec3::from(end) + offset).to_array();
                (at.iter().all(|value| value.is_finite()) && kind.anchor() != at)
                    .then(|| kind.with_end(at))
            }),
            grana_figure::AnnotationPart::Body => offset
                .is_finite()
                .then(|| kind.translated(offset.to_array())),
        };
        if let Some(kind) = next {
            self.apply(vec![Command::SetAnnotationKind { id, kind }]);
        }
    }

    pub(super) fn annotation_offset(
        &self,
        pane: usize,
        id: AnnotationId,
        delta: Vec2,
    ) -> Option<Vec3> {
        let scene = self.session.scene()?;
        let anchor = scene.annotations.get(id)?.kind().anchor();
        let pane = self.panes.pane(pane);
        let rect = pane.stage().viewport();
        if rect.height() <= 0.0 {
            return None;
        }
        let camera = pane.camera();
        let depth = (Vec3::from(anchor) - camera.eye()).dot(camera.forward());
        let per_point = camera.world_per_point(rect.height(), depth);
        Some(camera.right() * delta.x * per_point - camera.up() * delta.y * per_point)
    }

    pub(super) fn paint_mask(&mut self, pane: usize, drag: PaintDrag) {
        let Some(brush) = self.workspace.mask else {
            return;
        };
        let Some(point) = self.annotation_point(pane, drag.position) else {
            self.mask_path.clear();
            return;
        };
        let Some(scene) = self.session.scene() else {
            return;
        };
        let voxel = scene.dataset.voxel_size().min_element();
        let moved = self
            .mask_path
            .last()
            .is_some_and(|last| (Vec3::from(point) - Vec3::from(*last)).length() > 0.5 * voxel);
        if moved || self.mask_path.is_empty() {
            self.mask_path.push(point);
        }
        if !drag.finished {
            return;
        }
        let points = std::mem::take(&mut self.mask_path);
        if points.is_empty() {
            return;
        }
        let anchor = match self.mask_anchor(brush.set, points[0]) {
            Ok(Some(anchor)) => anchor,
            Ok(None) => {
                self.set_output_message("paint inside an object of the object set");
                return;
            }
            Err(fault) => {
                self.set_output_message(&fault.to_string());
                return;
            }
        };
        let (tool, mode) = match brush.tool {
            grana_editor::MaskBrushTool::Brush => (MaskTool::Brush, MaskMode::Add),
            grana_editor::MaskBrushTool::Erase => (MaskTool::Brush, MaskMode::Remove),
            grana_editor::MaskBrushTool::Wand => (MaskTool::Wand, MaskMode::Add),
        };
        let points = match tool {
            MaskTool::Brush => points,
            MaskTool::Wand => vec![point],
        };
        let time = scene.time();
        self.apply(vec![Command::PaintMask {
            set: brush.set,
            frame: time,
            anchor,
            tool,
            mode,
            radius: brush.radius,
            tolerance: brush.tolerance,
            points,
        }]);
        self.retarget_mask();
    }

    pub(super) fn paint_pixel(&mut self, pane: usize, drag: PaintDrag) {
        let Some(brush) = self.workspace.pixel else {
            return;
        };
        let Some(point) = self.annotation_point(pane, drag.position) else {
            self.mask_path.clear();
            return;
        };
        let Some(scene) = self.session.scene() else {
            return;
        };
        let voxel = scene.dataset.voxel_size().min_element();
        let moved = self
            .mask_path
            .last()
            .is_some_and(|last| (Vec3::from(point) - Vec3::from(*last)).length() > 0.5 * voxel);
        if moved || self.mask_path.is_empty() {
            self.mask_path.push(point);
        }
        if !drag.finished {
            return;
        }
        let points = std::mem::take(&mut self.mask_path);
        if points.is_empty() {
            return;
        }
        let time = scene.time();
        self.apply(vec![Command::PaintPixelStroke {
            channel: brush.channel,
            frame: time,
            class: brush.class.stroke(),
            radius: brush.radius,
            points,
        }]);
    }

    pub(super) fn mask_anchor(
        &self,
        set: ObjectSetId,
        point: [f32; 3],
    ) -> Result<Option<ObjectAnchor>, grana_i18n::Fault> {
        let Some(scene) = self.session.scene() else {
            return Ok(None);
        };
        let source = scene
            .objects
            .get(set)
            .and_then(|object| object.provenance().source())
            .unwrap_or(set);
        let Some(object) = scene.objects.get(source) else {
            return Ok(None);
        };
        let Some(frame) = object.frame_shared(scene.time())? else {
            return Ok(None);
        };
        let ObjectFrame::Surfaces(surfaces) = frame.as_ref() else {
            return Ok(None);
        };
        let anchors = surfaces
            .objects()
            .iter()
            .map(|statistics| ObjectAnchor::new(statistics.centroid(), statistics.bounds()))
            .collect::<Vec<_>>();
        let voxel = scene.dataset.spacing();
        Ok(grana_session::match_anchor(&anchors, point, voxel).map(|index| anchors[index]))
    }

    pub(super) fn retarget_mask(&mut self) {
        let Some(brush) = self.workspace.mask else {
            return;
        };
        let Some(scene) = self.session.scene() else {
            return;
        };
        if scene
            .objects
            .get(brush.set)
            .is_some_and(|object| object.provenance().masking().is_some())
        {
            return;
        }
        let Some(masked) = scene.objects.iter().find_map(|object| {
            object
                .provenance()
                .masking()
                .and_then(|(source, _)| (source == brush.set).then_some(object.id()))
        }) else {
            return;
        };
        self.workspace.mask = Some(MaskBrush {
            set: masked,
            ..brush
        });
    }

    pub(super) fn place_seed(&mut self, pane: usize, set: ObjectSetId, point: Vec2, remove: bool) {
        if self
            .session
            .scene()
            .is_none_or(|scene| scene.seed_source(set).is_some())
        {
            return;
        }
        let position = match self.panes.pane(pane).camera().slice() {
            Some(_) => match self.annotation_point(pane, point) {
                Some(position) => position,
                None => return,
            },
            None => {
                let Some((origin, direction)) = self.volume_ray(pane, point) else {
                    return;
                };
                let Some(scene) = self.session.scene() else {
                    return;
                };
                let channel = scene.objects.get(set).map_or(0, |object| object.channel());
                match scene.surface_ray(set, origin, direction) {
                    Ok(Some(hit)) => hit.to_array(),
                    Ok(None) => match self.session.seed_peak(channel, origin, direction) {
                        Ok(Some(peak)) => peak,
                        Ok(None) => match self.annotation_point(pane, point) {
                            Some(position) => position,
                            None => return,
                        },
                        Err(fault) => {
                            self.output = Some(fault.text(self.workspace.language));
                            return;
                        }
                    },
                    Err(fault) => {
                        self.output = Some(fault.text(self.workspace.language));
                        return;
                    }
                }
            }
        };
        let Some(scene) = self.session.scene() else {
            return;
        };
        let voxel = scene.dataset.voxel_size().min_element();
        let radius = 3.0 * voxel;
        if remove {
            let mut nearest: Option<(f32, usize)> = None;
            for (index, seed) in scene.seeds(set).iter().enumerate() {
                let distance = (Vec3::from(*seed) - Vec3::from(position)).length();
                if distance <= radius && nearest.is_none_or(|(best, _)| distance < best) {
                    nearest = Some((distance, index));
                }
            }
            if let Some((_, index)) = nearest {
                self.apply(vec![Command::RemoveSeed { set, index }]);
            }
            return;
        }
        self.apply(vec![Command::AddSeed { set, position }]);
    }

    pub(super) fn volume_ray(&self, pane: usize, point: Vec2) -> Option<(Vec3, Vec3)> {
        let pane = self.panes.pane(pane);
        let region = pane.stage().region();
        if region[2] == 0 || region[3] == 0 {
            return None;
        }
        let position = pane.stage().surface().pixels(point);
        let x = position.x;
        let y = position.y;
        let ndc = Vec2::new(
            2.0 * (x - region[0] as f32) / region[2] as f32 - 1.0,
            1.0 - 2.0 * (y - region[1] as f32) / region[3] as f32,
        );
        let aspect = region[2] as f32 / region[3] as f32;
        let ray = pane.camera().ray(ndc, aspect);
        Some((ray.origin, ray.direction))
    }

    pub(super) fn annotation_point(&self, pane: usize, point: Vec2) -> Option<[f32; 3]> {
        let scene = self.session.scene()?;
        let (origin, direction) = self.volume_ray(pane, point)?;
        let camera = self.panes.pane(pane).camera();
        let half = 0.5 * scene.dataset.world_size();
        let plane = camera.slice().map(|slice| slice.plane(camera.pivot()));
        let (normal, offset) = match plane {
            Some(plane) => (plane.normal(), plane.offset()),
            None => {
                match scene.surface_hit(origin, direction) {
                    Ok(Some(hit)) => return Some(hit.to_array()),
                    Ok(None) => {}
                    Err(error) => {
                        grana_log::alert!("the annotation cannot be placed on a surface: {error}");
                        return None;
                    }
                }
                let clip = scene.clip;
                if clip.enabled() {
                    (clip.normal(), clip.offset())
                } else {
                    let normal = camera.forward();
                    (normal, normal.dot(camera.pivot()))
                }
            }
        };
        let component = direction.dot(normal);
        if component.abs() <= 1.0e-6 {
            return None;
        }
        let distance = (offset - normal.dot(origin)) / component;
        if distance <= 0.0 {
            return None;
        }
        let position = (origin + direction * distance).clamp(-half, half);
        Some(position.to_array())
    }

    pub(super) fn place_annotation(&mut self, pane: usize, tool: AnnotationTool, point: Vec2) {
        let Some(position) = self.annotation_point(pane, point) else {
            return;
        };
        match tool {
            AnnotationTool::Point => {
                self.apply(vec![Command::AddPoint { at: position }]);
            }
            AnnotationTool::Distance => match self.workspace.annotation_pending.take() {
                Some(from) if from != position => {
                    self.apply(vec![Command::AddDistance { from, to: position }]);
                }
                Some(from) => self.workspace.annotation_pending = Some(from),
                None => self.workspace.annotation_pending = Some(position),
            },
            AnnotationTool::Text => {
                let text = grana_i18n::annotation::text_label(self.workspace.language);
                self.apply(vec![Command::AddText {
                    at: position,
                    text: text.to_string(),
                }]);
            }
            AnnotationTool::Roi => {}
        }
    }

    pub(super) fn pick(&mut self, pane: usize, point: Vec2, toggle: bool) {
        if self.pick_toggle.is_some() {
            return;
        }
        let Some(surface) = self.surface.as_ref() else {
            return;
        };
        let Some(engine) = self.engine.as_mut() else {
            return;
        };
        let pane_state = self.panes.pane(pane);
        let region = pane_state.stage().region();
        let position = pane_state.stage().surface().pixels(point);
        let x = position.x - region[0] as f32;
        let y = position.y - region[1] as f32;
        if x < 0.0 || y < 0.0 || x >= region[2] as f32 || y >= region[3] as f32 {
            return;
        }
        let point = [x.round() as u32, y.round() as u32];
        if engine.request_pick(
            surface.device(),
            surface.queue(),
            grana_render::SlotId::new(pane as u32),
            point,
        ) {
            self.pick_toggle = Some((pane, toggle));
        }
    }

    pub(super) fn poll_pick(&mut self) {
        let Some((_, toggle)) = self.pick_toggle else {
            return;
        };
        let Some(surface) = self.surface.as_ref() else {
            return;
        };
        let Some(engine) = self.engine.as_mut() else {
            return;
        };
        for index in 0..self.panes.active() {
            let slot = grana_render::SlotId::new(index as u32);
            if !engine.pick_pending(slot) {
                continue;
            }
            let picked = match engine.poll_pick(surface.device(), slot) {
                Ok(Some(picked)) => picked,
                Ok(None) => return,
                Err(detail) => {
                    self.fail(detail);
                    return;
                }
            };
            self.pick_toggle = None;
            let selection = match picked {
                Picked::Hit(selection) => Some(selection),
                Picked::Seed | Picked::Abandoned => return,
                Picked::Miss => None,
            };
            match (selection, toggle) {
                (Some(selection), true) => {
                    self.apply(vec![Command::ToggleSelect(selection)]);
                }
                (selection, _) => {
                    self.apply(vec![Command::Select(selection)]);
                }
            }
            return;
        }
    }
}

fn annotation_hit(
    surface: &Surface,
    session: &Session,
    pane: &grana_editor::Pane,
    placement: &mut Option<(AnnotationKey, Vec<grana_figure::PlacedAnnotation>)>,
    index: usize,
) -> Option<(AnnotationId, grana_figure::AnnotationPart)> {
    let pointer = surface.ui.input().position();
    if !pane.stage().contains(pointer) {
        return None;
    }
    let scene = session.scene()?;
    let rect = pane.stage().viewport();
    if rect.height() <= 0.0 {
        return None;
    }
    let camera = pane.camera();
    let key = AnnotationKey {
        revision: session.revision(),
        time: scene.time(),
        camera: camera.digest(),
        pane: index,
        rect: [
            rect.min.x.to_bits(),
            rect.min.y.to_bits(),
            rect.max.x.to_bits(),
            rect.max.y.to_bits(),
        ],
    };
    if placement.as_ref().is_none_or(|(held, _)| *held != key) {
        let items = grana_figure::annotations(scene, scene.time());
        let world = scene.dataset.world_size();
        let aspect = rect.width() / rect.height();
        let view_projection = camera.view_projection(aspect, 0.5 * world.length());
        *placement = Some((
            key,
            grana_figure::volume_annotations(&items, view_projection, rect),
        ));
    }
    let placed = &placement
        .as_ref()
        .expect("the annotation placement is cached")
        .1;
    grana_figure::pick_annotation(placed, pointer)
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct AnnotationKey {
    revision: grana_scene::Revision,
    time: u32,
    camera: u64,
    pane: usize,
    rect: [u32; 4],
}
