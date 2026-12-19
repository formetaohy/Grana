use std::time::{Duration, Instant};

use glam::{Vec2, Vec3};
use grana_editor::{
    AnnotationTool, FilamentEditor, FilamentHover, FilamentTool, GrabDrag, MaskBrush, PaintDrag,
    ToolDrag,
};
use grana_engine::Picked;
use grana_object::{FilamentEdit, ObjectId, SpineEdit, SpotEdit};
use grana_scene::{AnnotationId, AnnotationKind, Item, ObjectFrame, ObjectSetId, Selection};
use grana_session::{Command, MaskMode, MaskTool, ObjectAnchor, Session};
use grana_ui::Button as UiButton;
use winit::window::CursorIcon;

use super::input::interface_cursor;
use super::{App, Surface, TOOL_CLICK_SLOP};

struct PaneInteraction {
    pane: usize,
    interaction: grana_editor::Interaction,
    hovered: Option<(AnnotationId, grana_figure::AnnotationPart)>,
    pointer: Vec2,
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
        if !self.workspace.viewport_active() {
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
                workspace.seed.is_none()
                    && workspace.mask.is_none()
                    && workspace.pixel.is_none()
                    && workspace.filament.is_none()
                    && workspace.spine.is_none()
                    && workspace.spot.is_none()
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
                        || workspace.filament.is_some()
                        || workspace.spine.is_some()
                        || workspace.spot.is_some()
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
            let pointer = surface.ui.input().position();
            let mut next_filament_hover = None;
            let mut next_spine_target = None;
            for (index, pane) in panes.iter_active_mut() {
                if !pane.stage().laid_out() {
                    continue;
                }
                let hovered = (!blocked
                    && tool.is_none()
                    && workspace.seed.is_none()
                    && workspace.pixel.is_none()
                    && workspace.filament.is_none()
                    && workspace.spine.is_none()
                    && workspace.spot.is_none())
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
                if stage.contains(pointer) {
                    if let Some(editor) = workspace.filament {
                        next_filament_hover = Some(if blocked {
                            None
                        } else {
                            session.scene().and_then(|scene| {
                                filament_hover(
                                    scene,
                                    editor,
                                    &workspace.filament_draft,
                                    workspace.filament_attach.map(|(_, at)| at),
                                    camera,
                                    stage.viewport(),
                                    pointer,
                                )
                            })
                        });
                    }
                    if let Some(spine) = workspace.spine {
                        next_spine_target = Some(if blocked {
                            None
                        } else {
                            session.scene().and_then(|scene| {
                                let (base, _) = spine.base?;
                                grana_figure::plane_point(
                                    scene,
                                    camera,
                                    stage.viewport(),
                                    pointer,
                                    base,
                                )
                            })
                        });
                    }
                }
                interactions.push(PaneInteraction {
                    pane: index,
                    interaction,
                    hovered,
                    pointer,
                    crosshair,
                });
            }
            if let Some(editor) = workspace.filament.as_mut() {
                let hover = next_filament_hover.flatten();
                if editor.hover != hover {
                    editor.hover = hover;
                    surface.window.request_redraw();
                }
            }
            if let Some(spine) = workspace.spine.as_mut() {
                let target = next_spine_target.flatten();
                if spine.target != target {
                    spine.target = target;
                    surface.window.request_redraw();
                }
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
            let cursor = match (
                paint,
                workspace.seed.is_some(),
                tool.is_some()
                    || workspace.filament.is_some()
                    || workspace.spine.is_some()
                    || workspace.spot.is_some(),
                cursor,
            ) {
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
                pointer,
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
                self.annotation_press(pane, id, part, interaction.modifiers.alt, pointer);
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
                if self.workspace.spot.is_some() {
                    self.spot_click(pane, point);
                } else if self.workspace.spine.is_some() {
                    self.spine_click(pane, point);
                } else if self.workspace.filament.is_some() {
                    self.filament_click(pane, point);
                } else {
                    match self.workspace.seed {
                        Some(set) => self.place_seed(pane, set, point, interaction.modifiers.alt),
                        None => {
                            let toggle =
                                interaction.modifiers.shift || interaction.modifiers.control;
                            self.pick(pane, point, toggle);
                        }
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
            AnnotationTool::Point
            | AnnotationTool::Distance
            | AnnotationTool::Angle
            | AnnotationTool::Polyline
            | AnnotationTool::Contour
            | AnnotationTool::Text => {
                if !drag.finished || (drag.position - drag.start).length() > TOOL_CLICK_SLOP {
                    return;
                }
                if tool.path() {
                    let now = Instant::now();
                    let double = self.annotation_click.take().is_some_and(
                        |(clicked_pane, clicked_position, when)| {
                            clicked_pane == pane
                                && (drag.position - clicked_position).length() <= 6.0
                                && now.duration_since(when) <= Duration::from_millis(350)
                        },
                    );
                    if double {
                        self.finish_annotation_draft();
                        return;
                    }
                    self.annotation_click = Some((pane, drag.position, now));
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
                (at.iter().all(|value| value.is_finite())
                    && kind.end() != Some(at)
                    && kind.first() != Some(at))
                .then(|| kind.with_anchor(at))
            }
            grana_figure::AnnotationPart::Middle => kind.first().and_then(|first| {
                let at = (Vec3::from(first) + offset).to_array();
                (at.iter().all(|value| value.is_finite()) && kind.anchor() != at)
                    .then(|| kind.with_first(at))
            }),
            grana_figure::AnnotationPart::End => kind.end().and_then(|end| {
                let at = (Vec3::from(end) + offset).to_array();
                (at.iter().all(|value| value.is_finite()) && kind.anchor() != at)
                    .then(|| kind.with_end(at))
            }),
            grana_figure::AnnotationPart::Body => offset
                .is_finite()
                .then(|| kind.translated(offset.to_array())),
            grana_figure::AnnotationPart::Vertex(index) => kind
                .vertices()
                .and_then(|vertices| vertices.get(index).copied())
                .and_then(|vertex| {
                    let at = (Vec3::from(vertex) + offset).to_array();
                    at.iter()
                        .all(|value| value.is_finite())
                        .then(|| kind.with_vertex(index, at))
                        .flatten()
                }),
            grana_figure::AnnotationPart::Midpoint(segment) => {
                if let Some(next) = kind.insert_midpoint(segment, offset.to_array()) {
                    self.workspace.annotation_drag =
                        Some((id, grana_figure::AnnotationPart::Vertex(segment + 1)));
                    Some(next)
                } else {
                    None
                }
            }
            grana_figure::AnnotationPart::Segment(_) => offset
                .is_finite()
                .then(|| kind.translated(offset.to_array())),
        };
        if next.is_some() {
            self.annotation_press = None;
        }
        if let Some(kind) = next {
            self.apply(vec![Command::SetAnnotationKind { id, kind }]);
        }
    }

    fn annotation_press(
        &mut self,
        pane: usize,
        id: AnnotationId,
        part: grana_figure::AnnotationPart,
        alt: bool,
        pointer: Vec2,
    ) {
        let now = Instant::now();
        let double = self
            .annotation_press
            .take()
            .is_some_and(|(held, held_part, at)| {
                held == id
                    && held_part == part
                    && now.duration_since(at) <= Duration::from_millis(350)
            });
        if alt && let grana_figure::AnnotationPart::Vertex(index) = part {
            self.remove_annotation_vertex(id, index);
            return;
        }
        if double {
            match part {
                grana_figure::AnnotationPart::Vertex(index) => {
                    self.remove_annotation_vertex(id, index);
                    return;
                }
                grana_figure::AnnotationPart::Segment(segment) => {
                    self.insert_annotation_vertex(pane, id, segment, pointer);
                    return;
                }
                _ => {}
            }
        }
        self.annotation_press = Some((id, part, now));
        self.workspace.annotation_drag = Some((id, part));
        self.apply(vec![Command::SelectAnnotation(Some(id))]);
    }

    fn remove_annotation_vertex(&mut self, id: AnnotationId, index: usize) {
        let Some(scene) = self.session.scene() else {
            return;
        };
        let Some(annotation) = scene.annotations.get(id) else {
            return;
        };
        let Some(next) = annotation.kind().remove_vertex(index) else {
            return;
        };
        self.apply(vec![Command::SetAnnotationKind { id, kind: next }]);
        self.request_redraw();
    }

    fn insert_annotation_vertex(
        &mut self,
        pane: usize,
        id: AnnotationId,
        segment: usize,
        pointer: Vec2,
    ) {
        let prepared = {
            let Some(scene) = self.session.scene() else {
                return;
            };
            let Some(annotation) = scene.annotations.get(id) else {
                return;
            };
            let kind = annotation.kind();
            let Some((from, to)) = kind.segment(segment) else {
                return;
            };
            let pane_state = self.panes.pane(pane);
            let rect = pane_state.stage().viewport();
            if rect.height() <= 0.0 {
                return;
            }
            let camera = pane_state.camera();
            let world = scene.dataset.world_size();
            let projection =
                camera.view_projection(rect.width() / rect.height(), 0.5 * world.length());
            let Some(a) = grana_figure::project(projection, Vec3::from(from), rect) else {
                return;
            };
            let Some(b) = grana_figure::project(projection, Vec3::from(to), rect) else {
                return;
            };
            let axis = b - a;
            let length = axis.length_squared();
            let along = if length <= 1.0e-9 {
                0.5
            } else {
                ((pointer - a).dot(axis) / length).clamp(0.05, 0.95)
            };
            let at = Vec3::from(from).lerp(Vec3::from(to), along).to_array();
            (kind, at)
        };
        let (kind, at) = prepared;
        let Some(next) = kind.with_inserted(segment, at) else {
            return;
        };
        self.apply(vec![Command::SetAnnotationKind { id, kind: next }]);
        self.request_redraw();
    }

    pub(super) fn finish_annotation_draft(&mut self) {
        let Some(tool) = self.workspace.annotation_tool else {
            return;
        };
        if !tool.path() {
            return;
        }
        let points = std::mem::take(&mut self.workspace.annotation_draft);
        let command = match tool {
            AnnotationTool::Polyline if AnnotationKind::try_polyline(points.clone()).is_some() => {
                Command::AddPolyline { points }
            }
            AnnotationTool::Contour if AnnotationKind::try_contour(points.clone()).is_some() => {
                Command::AddContour { points }
            }
            _ => {
                self.workspace.annotation_draft = points;
                return;
            }
        };
        self.workspace.annotation_tool = None;
        self.annotation_click = None;
        self.apply(vec![command]);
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
                self.set_output_message(grana_i18n::object::paint_inside_object(
                    self.workspace.language,
                ));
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
        if !matches!(
            frame.kind(),
            grana_scene::ObjectKind::Surfaces | grana_scene::ObjectKind::Cells
        ) {
            return Ok(None);
        }
        let anchors = frame.anchors();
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
            AnnotationTool::Angle => {
                match (
                    self.workspace.annotation_pending,
                    self.workspace.annotation_extra,
                ) {
                    (None, _) => self.workspace.annotation_pending = Some(position),
                    (Some(vertex), None) if vertex != position => {
                        self.workspace.annotation_extra = Some(position);
                    }
                    (Some(vertex), Some(first)) if vertex != position => {
                        self.workspace.annotation_pending = None;
                        self.workspace.annotation_extra = None;
                        self.apply(vec![Command::AddAngle {
                            vertex,
                            first,
                            second: position,
                        }]);
                    }
                    (Some(_), _) => {}
                }
            }
            AnnotationTool::Polyline | AnnotationTool::Contour => {
                self.push_annotation_point(pane, tool, point, position);
            }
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

    fn push_annotation_point(
        &mut self,
        pane: usize,
        tool: AnnotationTool,
        point: Vec2,
        position: [f32; 3],
    ) {
        let minimum = if tool == AnnotationTool::Contour {
            3
        } else {
            2
        };
        let near_first = {
            let Some(scene) = self.session.scene() else {
                return;
            };
            let Some(first) = self.workspace.annotation_draft.first().copied() else {
                self.workspace.annotation_draft.push(position);
                return;
            };
            if self.workspace.annotation_draft.len() < minimum {
                false
            } else {
                let pane_state = self.panes.pane(pane);
                let rect = pane_state.stage().viewport();
                if rect.height() <= 0.0 {
                    false
                } else {
                    let camera = pane_state.camera();
                    let world = scene.dataset.world_size();
                    let projection =
                        camera.view_projection(rect.width() / rect.height(), 0.5 * world.length());
                    grana_figure::project(projection, Vec3::from(first), rect)
                        .is_some_and(|at| at.distance(point) <= 10.0)
                }
            }
        };
        if near_first {
            self.finish_annotation_draft();
            return;
        }
        let draft = &mut self.workspace.annotation_draft;
        if draft.last() != Some(&position) && draft.len() < grana_scene::VERTEX_LIMIT {
            draft.push(position);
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

impl App {
    pub(super) fn spot_click(&mut self, pane: usize, point: Vec2) {
        let Some(editor) = self.workspace.spot else {
            return;
        };
        let Some(scene) = self.session.scene() else {
            return;
        };
        let time = scene.time();
        let command = match editor.tool {
            grana_editor::SpotTool::Add => {
                let Some(position) = self.annotation_point(pane, point) else {
                    return;
                };
                Some(Command::EditSpot {
                    set: editor.set,
                    edit: SpotEdit::add(time, position, editor.radius),
                })
            }
            grana_editor::SpotTool::Move if editor.anchor.is_some() => {
                let anchor = editor.anchor.expect("the move branch carries its anchor");
                let Some(position) = self.annotation_point(pane, point) else {
                    return;
                };
                Some(Command::EditSpot {
                    set: editor.set,
                    edit: SpotEdit::move_to(time, anchor, position),
                })
            }
            grana_editor::SpotTool::Move => {
                let pane_state = self.panes.pane(pane);
                let rect = pane_state.stage().viewport();
                let camera = pane_state.camera();
                let Some(object) = scene.objects.get(editor.set) else {
                    return;
                };
                let Some(frame) = object.frame_handle(time) else {
                    return;
                };
                let Some(ObjectFrame::Spots(spots)) = frame.resident_frame() else {
                    return;
                };
                let projection = camera.view_projection(
                    rect.width() / rect.height().max(1.0),
                    0.5 * scene.dataset.world_size().length(),
                );
                let mut best: Option<(f32, ObjectId, ObjectAnchor)> = None;
                for (index, spot) in spots.spots().iter().enumerate() {
                    if !object.visible_object(time, index).unwrap_or(true) {
                        continue;
                    }
                    let Some(id) = spots.id(index) else {
                        continue;
                    };
                    let Some(at) =
                        grana_figure::project(projection, Vec3::from(spot.center()), rect)
                    else {
                        continue;
                    };
                    let distance = at.distance(point);
                    if distance > 16.0 || best.as_ref().is_some_and(|(held, ..)| distance >= *held)
                    {
                        continue;
                    }
                    best = Some((distance, id, spot.anchor()));
                }
                let Some((_, id, anchor)) = best else {
                    return;
                };
                if let Some(editor) = self.workspace.spot.as_mut() {
                    editor.anchor = Some(anchor);
                }
                self.apply(vec![Command::Select(Some(Selection {
                    set: editor.set,
                    item: Item::Object(id),
                }))]);
                self.request_redraw();
                return;
            }
        };
        if let Some(command) = command {
            if let Some(editor) = self.workspace.spot.as_mut() {
                editor.anchor = None;
            }
            self.apply(vec![command]);
            self.retarget_spot();
        }
    }

    pub(super) fn retarget_spot(&mut self) {
        let Some(editor) = self.workspace.spot else {
            return;
        };
        let Some(scene) = self.session.scene() else {
            return;
        };
        let next = scene
            .objects
            .iter()
            .find(|set| {
                set.provenance()
                    .spot_editing()
                    .is_some_and(|(source, _)| source == editor.set)
            })
            .map(|set| set.id());
        if let Some(next) = next
            && let Some(editor) = self.workspace.spot.as_mut()
        {
            editor.set = next;
        }
    }

    pub(super) fn validate_spot(&mut self) {
        let Some(editor) = self.workspace.spot else {
            return;
        };
        let held = self.session.scene().is_some_and(|scene| {
            scene
                .objects
                .get(editor.set)
                .is_some_and(|set| set.kind() == grana_scene::ObjectKind::Spots)
        });
        if !held {
            self.workspace.spot = None;
        }
    }
}

enum SpineClick {
    Base([f32; 3], f32),
    Add(Command),
}

impl App {
    pub(super) fn spine_click(&mut self, pane: usize, point: Vec2) {
        let Some(editor) = self.workspace.spine else {
            return;
        };
        let outcome = {
            let Some(scene) = self.session.scene() else {
                return;
            };
            let pane_state = self.panes.pane(pane);
            let rect = pane_state.stage().viewport();
            let camera = pane_state.camera();
            let time = scene.time();
            let voxel = scene.dataset.voxel_size().min_element();
            if let Some((base, radius)) = editor.base {
                let Some(target) = grana_figure::plane_point(scene, camera, rect, point, base)
                else {
                    return;
                };
                if Vec3::from(target).distance(Vec3::from(base)) <= 1.0e-6 {
                    return;
                }
                let neck = (2.0 * radius).max(0.5 * voxel);
                let head = 2.0 * neck;
                SpineClick::Add(Command::EditSpine {
                    set: editor.set,
                    edit: SpineEdit::add(time, base, target, neck, head),
                })
            } else {
                let source = scene
                    .objects
                    .get(editor.set)
                    .and_then(|set| set.provenance().spines())
                    .map(|(source, _)| source);
                let Some(source) = source else {
                    return;
                };
                let Some(hit) =
                    grana_figure::pick_filament(scene, source, camera, rect, point, 16.0)
                else {
                    return;
                };
                SpineClick::Base(hit.point(), hit.radius().max(voxel))
            }
        };
        match outcome {
            SpineClick::Base(base, radius) => {
                if let Some(editor) = self.workspace.spine.as_mut() {
                    editor.base = Some((base, radius));
                    editor.target = None;
                }
            }
            SpineClick::Add(command) => {
                if let Some(editor) = self.workspace.spine.as_mut() {
                    editor.base = None;
                    editor.target = None;
                }
                self.apply(vec![command]);
            }
        }
    }

    pub(super) fn validate_spine(&mut self) {
        let Some(editor) = self.workspace.spine else {
            return;
        };
        let held = self.session.scene().is_some_and(|scene| {
            scene
                .objects
                .get(editor.set)
                .is_some_and(|set| set.kind() == grana_scene::ObjectKind::Spines)
        });
        if !held {
            self.workspace.spine = None;
        }
    }
}

enum FilamentClick {
    Select {
        object: usize,
        id: ObjectId,
        branch: usize,
    },
    Pending {
        object: usize,
        id: ObjectId,
        branch: usize,
        base: [f32; 3],
        radius: f32,
    },
    Edit {
        object: usize,
        command: Command,
    },
}

impl App {
    pub(super) fn filament_click(&mut self, pane: usize, point: Vec2) {
        let Some(editor) = self.workspace.filament else {
            return;
        };
        if editor.tool.drawing() {
            self.filament_draw_click(pane, point, editor);
            return;
        }
        let outcome = {
            let Some(scene) = self.session.scene() else {
                return;
            };
            let pane_state = self.panes.pane(pane);
            let rect = pane_state.stage().viewport();
            let camera = pane_state.camera();
            let time = scene.time();
            let active = filament_active(scene, editor);
            let hit = grana_figure::pick_filament(scene, editor.set, camera, rect, point, 16.0);
            if let Some((base, radius)) = editor.pending {
                let index = active.or(hit.map(|hit| hit.object()));
                let Some(index) = index else {
                    return;
                };
                let center = filament_centroid(scene, editor.set, index).unwrap_or(base);
                let Some(target) = grana_figure::plane_point(scene, camera, rect, point, center)
                else {
                    return;
                };
                let Some(anchor) = filament_anchor(scene, editor.set, index, time) else {
                    return;
                };
                let edit = match editor.tool {
                    FilamentTool::Extend => FilamentEdit::extend(time, anchor, base, target),
                    FilamentTool::AddBranch => {
                        FilamentEdit::add_branch(time, anchor, base, target, radius)
                    }
                    _ => return,
                };
                FilamentClick::Edit {
                    object: index,
                    command: Command::EditFilament {
                        set: editor.set,
                        edit,
                    },
                }
            } else {
                let Some(hit) = hit else {
                    return;
                };
                if Some(hit.object()) != active {
                    FilamentClick::Select {
                        object: hit.object(),
                        id: hit.id(),
                        branch: hit.branch(),
                    }
                } else {
                    match editor.tool {
                        FilamentTool::Extend | FilamentTool::AddBranch => FilamentClick::Pending {
                            object: hit.object(),
                            id: hit.id(),
                            branch: hit.branch(),
                            base: hit.point(),
                            radius: hit.radius(),
                        },
                        FilamentTool::TrimRoot
                        | FilamentTool::TrimBranch
                        | FilamentTool::RemoveBranch
                        | FilamentTool::Draw => {
                            let Some(anchor) =
                                filament_anchor(scene, editor.set, hit.object(), time)
                            else {
                                return;
                            };
                            let kind = editor.tool;
                            let edit = match kind {
                                FilamentTool::TrimRoot => {
                                    FilamentEdit::trim_root(time, anchor, hit.point())
                                }
                                FilamentTool::TrimBranch => {
                                    FilamentEdit::trim_branch(time, anchor, hit.point())
                                }
                                FilamentTool::RemoveBranch => {
                                    FilamentEdit::remove_branch(time, anchor, hit.point())
                                }
                                _ => unreachable!("a branch edit trims or removes a branch"),
                            };
                            FilamentClick::Edit {
                                object: hit.object(),
                                command: Command::EditFilament {
                                    set: editor.set,
                                    edit,
                                },
                            }
                        }
                    }
                }
            }
        };
        match outcome {
            FilamentClick::Select { object, id, branch } => {
                let set = editor.set;
                if let Some(editor) = self.workspace.filament.as_mut() {
                    editor.object = Some(object);
                    editor.pending = None;
                    editor.hover = None;
                }
                self.workspace.filament_branch = Some((set, id, branch));
                self.apply(vec![Command::Select(Some(Selection {
                    set,
                    item: Item::Object(id),
                }))]);
            }
            FilamentClick::Pending {
                object,
                id,
                branch,
                base,
                radius,
            } => {
                let set = editor.set;
                if let Some(editor) = self.workspace.filament.as_mut() {
                    editor.object = Some(object);
                    editor.pending = Some((base, radius));
                    editor.hover = None;
                }
                self.workspace.filament_branch = Some((set, id, branch));
                self.apply(vec![Command::Select(Some(Selection {
                    set,
                    item: Item::Object(id),
                }))]);
            }
            FilamentClick::Edit { object, command } => {
                if let Some(editor) = self.workspace.filament.as_mut() {
                    editor.object = Some(object);
                    editor.pending = None;
                    editor.hover = None;
                }
                self.workspace.filament_branch = None;
                self.apply(vec![command]);
                self.retarget_filament();
            }
        }
    }

    fn filament_draw_click(&mut self, pane: usize, point: Vec2, editor: FilamentEditor) {
        let drafting =
            !self.workspace.filament_draft.is_empty() || self.workspace.filament_attach.is_some();
        if drafting {
            let now = Instant::now();
            let double =
                self.filament_click
                    .take()
                    .is_some_and(|(clicked_pane, clicked_position, when)| {
                        clicked_pane == pane
                            && (point - clicked_position).length() <= 6.0
                            && now.duration_since(when) <= Duration::from_millis(350)
                    });
            if double {
                self.dispatch(grana_editor::Message::FinishFilamentDraft);
                self.request_redraw();
                return;
            }
        }
        if !drafting
            && let Some(outcome) = {
                let scene = self.session.scene();
                let pane_state = self.panes.pane(pane);
                let rect = pane_state.stage().viewport();
                let camera = pane_state.camera();
                scene.and_then(|scene| {
                    let hit =
                        grana_figure::pick_filament(scene, editor.set, camera, rect, point, 16.0)?;
                    let anchor = filament_anchor(scene, editor.set, hit.object(), scene.time())?;
                    Some((hit.object(), anchor, hit.point()))
                })
            }
        {
            let (object, anchor, at) = outcome;
            if let Some(editor) = self.workspace.filament.as_mut() {
                editor.object = Some(object);
                editor.hover = None;
            }
            self.workspace.filament_attach = Some((anchor, at));
            self.request_redraw();
            return;
        }
        let Some(position) = self.annotation_point(pane, point) else {
            return;
        };
        let last = self
            .workspace
            .filament_draft
            .last()
            .copied()
            .or(self.workspace.filament_attach.map(|(_, at)| at));
        if last.is_some_and(|last| Vec3::from(last).distance(Vec3::from(position)) <= 1.0e-6) {
            return;
        }
        self.workspace.filament_draft.push(position);
        self.filament_click = Some((pane, point, Instant::now()));
        self.request_redraw();
    }

    pub(super) fn retarget_filament(&mut self) {
        let Some(editor) = self.workspace.filament else {
            return;
        };
        let Some(scene) = self.session.scene() else {
            return;
        };
        let next = scene
            .objects
            .iter()
            .find(|set| {
                set.provenance()
                    .filament_editing()
                    .is_some_and(|(source, _)| source == editor.set)
            })
            .map(|set| set.id());
        if let Some(next) = next
            && let Some(editor) = self.workspace.filament.as_mut()
        {
            editor.set = next;
        }
    }

    pub(super) fn sync_filament_selection(&mut self) {
        let Some(editor) = self.workspace.filament else {
            return;
        };
        let Some(index) = editor.object else {
            return;
        };
        let Some(scene) = self.session.scene() else {
            return;
        };
        if scene.selection().is_some() {
            return;
        }
        let Some(set) = scene.objects.get(editor.set) else {
            return;
        };
        let Some(frame) = set.frame_handle(scene.time()) else {
            return;
        };
        let Some(id) = frame.id_of(index) else {
            return;
        };
        self.apply(vec![Command::Select(Some(Selection {
            set: editor.set,
            item: Item::Object(id),
        }))]);
    }

    pub(super) fn validate_filament(&mut self) {
        let Some(editor) = self.workspace.filament else {
            return;
        };
        let held = self
            .session
            .scene()
            .is_some_and(|scene| scene.objects.get(editor.set).is_some());
        if !held {
            self.workspace.filament = None;
            self.workspace.filament_branch = None;
            self.workspace.filament_draft.clear();
            self.workspace.filament_attach = None;
        }
    }
}

fn filament_active(scene: &grana_scene::Scene, editor: FilamentEditor) -> Option<usize> {
    let set = scene.objects.get(editor.set)?;
    let frame = set.frame_handle(scene.time())?;
    let frame = frame.resident_frame()?;
    let ObjectFrame::Filaments(filaments) = frame else {
        return None;
    };
    if let Some(selection) = scene.selection()
        && selection.set == editor.set
        && let Item::Object(id) = selection.item
        && let Some(index) = filaments.index_of(id)
    {
        return Some(index);
    }
    editor
        .object
        .filter(|index| *index < filaments.object_count())
}

fn filament_hover(
    scene: &grana_scene::Scene,
    editor: FilamentEditor,
    draft: &[[f32; 3]],
    anchor: Option<[f32; 3]>,
    camera: &grana_display::Camera,
    rect: grana_ui::Rect,
    pointer: Vec2,
) -> Option<FilamentHover> {
    let active = filament_active(scene, editor);
    let hit = grana_figure::pick_filament(scene, editor.set, camera, rect, pointer, 16.0);
    let mut hover = FilamentHover::default();
    if let Some(hit) = hit
        && (editor.tool.drawing() || active.is_none() || active == Some(hit.object()))
    {
        hover.object = Some(hit.object());
        hover.branch = Some(hit.branch());
        hover.point = Some(hit.point());
        hover.radius = Some(hit.radius());
    }
    if let Some((base, _)) = editor.pending {
        let center = active
            .or(hover.object)
            .and_then(|index| filament_centroid(scene, editor.set, index))
            .or(hover.point)
            .unwrap_or(base);
        hover.target = grana_figure::plane_point(scene, camera, rect, pointer, center);
    } else if editor.tool.drawing() {
        let center = draft
            .last()
            .copied()
            .or(anchor)
            .or(hover.point)
            .unwrap_or_else(|| camera.pivot().to_array());
        hover.target = grana_figure::plane_point(scene, camera, rect, pointer, center);
    }
    (hover.branch.is_some() || hover.target.is_some()).then_some(hover)
}

fn filament_centroid(
    scene: &grana_scene::Scene,
    set: ObjectSetId,
    index: usize,
) -> Option<[f32; 3]> {
    let object = scene.objects.get(set)?;
    let frame = object.frame_handle(scene.time())?;
    let frame = frame.resident_frame()?;
    let ObjectFrame::Filaments(filaments) = frame else {
        return None;
    };
    filaments
        .objects()
        .get(index)
        .map(|statistics| statistics.centroid())
}

fn filament_anchor(
    scene: &grana_scene::Scene,
    set: ObjectSetId,
    index: usize,
    time: u32,
) -> Option<ObjectAnchor> {
    let object = scene.objects.get(set)?;
    let frame = object.frame_handle(time)?;
    let frame = frame.resident_frame()?;
    let ObjectFrame::Filaments(filaments) = frame else {
        return None;
    };
    let statistics = filaments.objects().get(index)?;
    Some(ObjectAnchor::new(
        statistics.centroid(),
        statistics.bounds(),
    ))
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
