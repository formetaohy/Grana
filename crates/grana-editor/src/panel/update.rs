use grana_object::ObjectId;
use grana_scene::Retention;
use grana_session::{Command, SessionView};

use super::{Frame, Layout, Panel};
use crate::message::{Message, UpdateAction};
use crate::panes::Panes;
use crate::prompt::{Choice as PromptChoice, Prompt};
use crate::state::{CalibrationSheet, UpdateRequest, Workspace};
use crate::tool::Lineage;
use crate::{Dialog, Tool};

pub(super) fn apply(
    ui: &mut grana_ui::Ui<Message>,
    actions: Vec<Message>,
    view: &SessionView<'_>,
    panes: &mut Panes,
    workspace: &mut Workspace,
    frame: &mut Frame,
) {
    let commands = &mut frame.commands;
    let blocked = workspace.prompt.is_some();
    for action in actions {
        if blocked && !matches!(action, Message::ResolvePrompt(_)) {
            continue;
        }
        match action {
            Message::Noop => {}
            Message::Copy(text) => ui.copy(&text),
            Message::Command(command) => {
                let busy = view.io.loading.is_some()
                    && matches!(
                        command,
                        Command::OpenImage
                            | Command::OpenAny
                            | Command::OpenTiles
                            | Command::OpenRecent(_)
                            | Command::OpenPackage
                            | Command::OpenDataset
                            | Command::OpenProject
                            | Command::SaveProject
                            | Command::SaveProjectAs
                            | Command::SaveSnapshot
                    );
                if matches!(
                    command,
                    Command::Track(_)
                        | Command::CutTrack { .. }
                        | Command::JoinTracks { .. }
                        | Command::DivideTracks { .. }
                        | Command::MergeTracks { .. }
                        | Command::ReparentTrack { .. }
                        | Command::DetachTrack { .. }
                ) {
                    workspace.cancel_lineage();
                }
                if !busy {
                    commands.push(command);
                }
            }
            Message::SetPanel(panel) => {
                if panel.is_some_and(|panel| !panel.available(view)) {
                    continue;
                }
                if panel != Some(Panel::Tracks) {
                    workspace.cancel_lineage();
                }
                workspace.navigation.select(panel);
                if panel == Some(Panel::Statistics)
                    && view.measure.set().is_none()
                    && view.access.author()
                    && let Some(set) = view.scene.and_then(default_measure_set)
                {
                    commands.push(Command::SetMeasureSet(Some(set)));
                }
            }
            Message::Inspect(inspector) => {
                let current = &mut workspace.navigation.inspector;
                *current = (*current != Some(inspector)).then_some(inspector);
            }
            Message::ShowObjects => {
                workspace.navigation.inspector = Some(crate::Inspector::Objects);
                workspace.navigation.select(None);
            }
            Message::SetLanguage(language) => workspace.language = language,
            Message::SetAutosave(autosave) => workspace.settings.autosave = autosave,
            Message::SetBudget(budget) => workspace.settings.budget = budget,
            Message::SettingsAction(request) => workspace.settings.request = Some(request),
            Message::Update(action) => match action {
                UpdateAction::Check => workspace.update.request = Some(UpdateRequest::Check),
                UpdateAction::Download => workspace.update.request = Some(UpdateRequest::Download),
                UpdateAction::Cancel => workspace.update.request = Some(UpdateRequest::Cancel),
                UpdateAction::Apply => workspace.update.request = Some(UpdateRequest::Apply),
                UpdateAction::Notes => workspace.update.request = Some(UpdateRequest::Notes),
                UpdateAction::ToggleCheck => {
                    workspace.update.request = Some(UpdateRequest::ToggleCheck);
                }
            },
            Message::SetSettings(tab) => {
                workspace.navigation.dialog = Dialog::Settings;
                workspace.settings.tab = tab;
            }
            Message::SetExportPanel(tab) => {
                workspace.navigation.dialog = Dialog::Export;
                workspace.export_panel.tab = tab;
            }
            Message::SetExportSet(set) => workspace.export_panel.set = Some(set),
            Message::SetExportMeshEvery(every) => workspace.export_panel.mesh_every = every,
            Message::SetDockHeight(delta) => {
                let timed = view.scene.is_some_and(|scene| scene.frame_count() > 1);
                let height = Layout::height(workspace.navigation.height, ui.size(), timed);
                workspace.navigation.height = Layout::height(height + delta, ui.size(), timed);
            }
            Message::SetColumnWidth { column, width } => {
                workspace.column_widths.insert(column, width);
            }
            Message::ToggleOpen(key) => workspace.disclosures.toggle(key),
            Message::ExpandObject { set, open } => {
                if open {
                    workspace.expanded.insert(set);
                } else {
                    workspace.expanded.remove(&set);
                }
            }
            Message::BeginRename(set) => workspace.renaming = Some(set),
            Message::EndRename => workspace.renaming = None,
            Message::RenameObject { set, name } => {
                if view
                    .scene
                    .is_some_and(|scene| scene.objects.get(set).is_some())
                {
                    commands.push(Command::RenameObject { set, name });
                }
                workspace.renaming = None;
            }
            Message::SetRelation {
                source,
                target,
                shift,
            } => workspace.relation = Some((source, target, shift)),
            Message::OpenRelation {
                source,
                target,
                shift,
            } => {
                workspace.relation = Some((source, target, shift));
                workspace.navigation.select(Some(Panel::Relations));
            }
            Message::SetRelationMetric(index) => {
                if let Some(metric) = crate::state::RelationMetric::ALL.get(index).copied() {
                    workspace.relation_metric = metric;
                    workspace.relation_filter = 0.0;
                }
            }
            Message::SetRelationFilter(value) => {
                workspace.relation_filter = value.clamp(0.0, 1.0);
            }
            Message::SetDistributionStyle(index) => {
                if let Some(style) = crate::state::DistributionStyle::ALL.get(index) {
                    workspace.distribution_style = *style;
                }
            }
            Message::SetComparisonMetric(key) => {
                workspace.comparison_metric = Some(key);
            }
            Message::SetComparisonAxis(index) => {
                if let Some(axis) = crate::state::ComparisonAxis::ALL.get(index).copied() {
                    workspace.comparison_axis = axis;
                    workspace.comparison_open = None;
                }
            }
            Message::SetComparisonGroup(group) => {
                workspace.comparison_group = group;
                workspace.comparison_key = None;
            }
            Message::SetComparisonKey(key) => workspace.comparison_key = key,
            Message::ToggleComparisonDetail(index) => {
                if let Some(slot) = workspace.batch_chart.slots.get(index).cloned() {
                    workspace.comparison_open = if workspace.comparison_open.as_ref() == Some(&slot)
                    {
                        None
                    } else {
                        Some(slot)
                    };
                }
            }
            Message::SelectPair {
                source,
                target,
                objects,
            } => {
                let first = grana_scene::Selection {
                    set: source,
                    item: grana_scene::Item::Object(objects.0),
                };
                let second = grana_scene::Selection {
                    set: target,
                    item: grana_scene::Item::Object(objects.1),
                };
                commands.push(Command::Select(Some(first)));
                if first != second {
                    commands.push(Command::ToggleSelect(second));
                }
            }
            Message::BeginRemote => workspace.navigation.dialog = Dialog::Remote,
            Message::OpenRemote(url) => {
                workspace.navigation.dialog = Dialog::None;
                if view.io.loading.is_none() {
                    commands.push(Command::OpenRemote(url));
                }
            }
            Message::SetPlaying(playing) => workspace.playback.play(playing),
            Message::SetPreviewing(previewing) => workspace.playback.preview(previewing),
            Message::SetPlaybackPosition(position) => workspace.playback.position = position,
            Message::SetPlaybackSelected(selected) => workspace.playback.selected = selected,
            Message::SetTrackSet(set) => {
                workspace.track_set = set;
                workspace.cancel_lineage();
            }
            Message::ExportLineage(set) => {
                workspace.track_set = Some(set);
                commands.push(Command::SaveLineage);
            }
            Message::SetJoin(join) => workspace.lineage = join.map_or(Lineage::Idle, Lineage::Join),
            Message::SetDivide(parent) => {
                workspace.lineage = parent.map_or(Lineage::Idle, |node| Lineage::Divide(node, None))
            }
            Message::SetMerge(child) => {
                workspace.lineage = child.map_or(Lineage::Idle, |node| Lineage::Merge(node, None))
            }
            Message::SetReparent(child) => {
                workspace.lineage = child.map_or(Lineage::Idle, Lineage::Reparent)
            }
            Message::PickDivide { set, daughter } => {
                let Lineage::Divide(parent, first) = workspace.lineage else {
                    continue;
                };
                let tracks = tracks(view.scene, set);
                match first {
                    Some(first) if divisible(tracks, parent, first, daughter) => {
                        commands.push(Command::DivideTracks {
                            set,
                            parent,
                            first,
                            second: daughter,
                        });
                        workspace.cancel_lineage();
                    }
                    None if dividable(tracks, parent, daughter) => {
                        workspace.lineage = Lineage::Divide(parent, Some(daughter))
                    }
                    _ => {}
                }
            }
            Message::PickMerge { set, parent } => {
                let Lineage::Merge(child, first) = workspace.lineage else {
                    continue;
                };
                if parent.0 >= child.0 || first == Some(parent) {
                    continue;
                }
                if let Some(first) = first {
                    commands.push(Command::MergeTracks {
                        set,
                        first,
                        second: parent,
                        child,
                    });
                    workspace.cancel_lineage();
                } else {
                    workspace.lineage = Lineage::Merge(child, Some(parent));
                }
            }
            Message::PickReparent { set, parent } => {
                if let Lineage::Reparent(child) = workspace.lineage
                    && reparentable(tracks(view.scene, set), child, parent)
                {
                    workspace.cancel_lineage();
                    commands.push(Command::ReparentTrack { set, child, parent });
                }
            }
            Message::CancelLineage => workspace.cancel_lineage(),
            Message::SetSeed(seed) => workspace.tool = seed.map_or(Tool::Navigate, Tool::Seed),
            Message::ArmMask(set) => {
                let radius = view.scene.map_or(1.0, |scene| {
                    (3.0 * scene.dataset.voxel_size().min_element()).max(0.1)
                });
                workspace.tool = Tool::Mask(crate::state::MaskBrush {
                    set,
                    tool: crate::state::MaskBrushTool::Brush,
                    radius,
                    tolerance: 0.05,
                });
            }
            Message::DisarmMask => workspace.tool = Tool::Navigate,
            Message::SetMaskTool(index) => {
                if let Tool::Mask(brush) = &mut workspace.tool
                    && let Some(tool) = crate::state::MaskBrushTool::ALL.get(index).copied()
                {
                    brush.tool = tool;
                }
            }
            Message::SetMaskRadius(value) => {
                if let Tool::Mask(brush) = &mut workspace.tool {
                    brush.radius = value.clamp(0.05, 50.0);
                }
            }
            Message::SetMaskTolerance(value) => {
                if let Tool::Mask(brush) = &mut workspace.tool {
                    brush.tolerance = value.clamp(0.0, 1.0);
                }
            }
            Message::SetAnnotationTool(tool) => workspace.tool = Tool::annotate(tool),
            Message::SetClassifierFeatures { set, features } => {
                workspace.classifier.insert(set, features);
            }
            Message::FitView => {
                workspace.flight = None;
                if let Some(scene) = view.scene {
                    let pane = panes.focused_pane_mut();
                    let aspect = pane.stage().aspect();
                    crate::fitting::fit_camera(scene, pane.camera_mut(), aspect);
                }
            }
            Message::ToggleGallery | Message::SetMode(_) => {
                let mode = match action {
                    Message::SetMode(mode) => mode,
                    _ if panes.gallery() => crate::Mode::Volume,
                    _ => crate::Mode::Gallery,
                };
                if let Some(scene) = view.scene {
                    panes.switch(mode, scene);
                }
                workspace.flight = None;
            }
            Message::SetCameraProjection(index) => {
                if let Some(projection) = grana_display::CameraProjection::from_index(index) {
                    panes
                        .focused_pane_mut()
                        .camera_mut()
                        .set_projection(projection);
                }
            }
            Message::ToggleSlice(enabled) => {
                workspace.flight = None;
                if let Some(scene) = view.scene {
                    let pane = panes.focused_pane_mut();
                    if enabled {
                        let axis = pane.camera().slice().map_or(2, |slice| slice.axis());
                        let aspect = pane.stage().aspect();
                        crate::fitting::enter_slice(scene, pane.camera_mut(), axis, aspect);
                    } else {
                        pane.camera_mut().clear_slice();
                    }
                }
            }
            Message::SetSliceAxis(axis) => {
                workspace.flight = None;
                if let Some(scene) = view.scene
                    && axis < 3
                {
                    let pane = panes.focused_pane_mut();
                    let aspect = pane.stage().aspect();
                    crate::fitting::enter_slice(scene, pane.camera_mut(), axis, aspect);
                }
            }
            Message::SetSliceDepth(at) => {
                workspace.flight = None;
                if let Some(scene) = view.scene {
                    crate::fitting::set_slice_depth(
                        scene,
                        panes.focused_pane_mut().camera_mut(),
                        at,
                    );
                }
            }
            Message::SetAperture(value) => {
                panes
                    .focused_pane_mut()
                    .camera_mut()
                    .set_aperture(value.clamp(0.0, grana_display::APERTURE_LIMIT));
            }
            Message::SetFocus(value) => {
                panes
                    .focused_pane_mut()
                    .camera_mut()
                    .set_focus(value.clamp(1.0e-3, grana_display::FOCUS_LIMIT));
            }
            Message::FocusCamera => {
                workspace.flight = None;
                panes.focused_pane_mut().camera_mut().focus_at_pivot();
            }
            Message::SetPsfThreshold(value) => {
                workspace.psf_threshold = value.clamp(1.0, 64.0);
            }
            Message::SetPsfSeparation(value) => {
                workspace.psf_separation = value.clamp(0.1, 50.0);
            }
            Message::SetPluginParameter {
                plugin,
                capability,
                index,
                value,
            } => {
                let entry = grana_plugin_host::Registry::installed()
                    .entries()
                    .into_iter()
                    .find(|entry| entry.name() == plugin);
                if let Some(entry) = entry
                    && let Some(parameter) = entry.parameters(capability).get(index)
                {
                    let mut values = workspace.plugin_values(&entry, capability);
                    values[index] = parameter.clamp(value);
                    workspace.plugin_params.insert((plugin, capability), values);
                }
            }
            Message::SetExport(export) => {
                commands.push(Command::SetExport(export));
            }
            Message::Plot(event) => crate::plot::apply(
                event,
                view.measure,
                view.scene,
                panes.focus(),
                panes.focused_pane_mut().camera_mut(),
                workspace,
                commands,
            ),
            Message::Locate(row) => {
                if let Some((set, observation)) = crate::plot::locate(view.measure, row, commands)
                    && let Some(scene) = view.scene
                {
                    crate::fitting::focus_observation(
                        scene,
                        set,
                        observation,
                        panes.focus(),
                        panes.focused_pane_mut().camera_mut(),
                        workspace,
                    );
                }
            }
            Message::Preview(preview) => workspace.preview = preview,
            Message::ClearGates => crate::plot::clear_gates(view.measure, commands),
            Message::Region { axis, side, delta } => {
                let Some(scene) = view.scene else {
                    continue;
                };
                let current = scene.region;
                let world = scene.dataset.world_size();
                let minimum = (1.0e-3 * world.min_element()).max(1.0e-5);
                let direction = if side == 0 { -1.0 } else { 1.0 };
                let half = current.half();
                let reach = 0.5 * world.abs().dot(current.axis(axis).abs()).max(minimum);
                let grown = (half[axis] + 0.5 * direction * delta).clamp(0.5 * minimum, reach);
                if grown != half[axis] {
                    let mut region = current;
                    let mut sizes = half;
                    sizes[axis] = grown;
                    let center =
                        current.center() + current.axis(axis) * (direction * (grown - half[axis]));
                    region.set_center(center.clamp(-0.5 * world, 0.5 * world));
                    region.set_half(sizes);
                    commands.push(Command::SetRegion(region));
                }
            }
            Message::BeginCalibration => {
                workspace.calibrate(view.scene.map(CalibrationSheet::of));
            }
            Message::SetVoxelField { axis, text } => {
                if axis >= 3 {
                    continue;
                }
                if let Some(sheet) = workspace.calibration.as_mut() {
                    sheet.fields[axis] = text;
                }
            }
            Message::CalibrationHover { axis, inside } => {
                if let Some(sheet) = workspace.calibration.as_mut() {
                    if inside {
                        sheet.hover = Some(axis);
                    } else if sheet.hover == Some(axis) {
                        sheet.hover = None;
                    }
                }
            }
            Message::ApplyCalibration => {
                let Some(sheet) = workspace.calibration.as_mut() else {
                    continue;
                };
                let Some(spacing) = crate::state::voxel_spacing(&sheet.fields) else {
                    continue;
                };
                workspace.navigation.dialog = Dialog::None;
                let Some(scene) = view.scene else {
                    continue;
                };
                match scene.recalibration_block(spacing) {
                    Some(block) => {
                        workspace.recalibration = Some(spacing);
                        workspace.prompt = Some(Prompt::Recalibrate {
                            held: block.work().to_string(),
                            blocked: block.blocked().map(str::to_string),
                        });
                    }
                    None => commands.push(Command::SetVoxelSize {
                        spacing,
                        retention: Retention::Results,
                    }),
                }
            }
            Message::DismissCalibration
            | Message::CancelUnmix
            | Message::DismissModal
            | Message::CancelRemote => workspace.navigation.dialog = Dialog::None,
            Message::BeginUnmix => {
                if let Some(scene) = view.scene {
                    workspace.unmix = Some(crate::state::UnmixSheet::of(scene, workspace.language));
                    workspace.navigation.dialog = Dialog::Unmix;
                }
            }
            Message::SetUnmixDyeName { dye, text } => {
                if let Some(sheet) = workspace.unmix.as_mut()
                    && let Some(row) = sheet.dyes.get_mut(dye)
                {
                    row.name = text;
                }
            }
            Message::SetUnmixCoefficient { dye, channel, text } => {
                if let Some(sheet) = workspace.unmix.as_mut()
                    && let Some(row) = sheet.dyes.get_mut(dye)
                    && let Some(field) = row.fields.get_mut(channel)
                {
                    *field = text;
                }
            }
            Message::AddUnmixDye => {
                if let (Some(sheet), Some(scene)) = (workspace.unmix.as_mut(), view.scene)
                    && sheet.dyes.len() < scene.base_channels()
                {
                    sheet.push_dye(scene.base_channels(), workspace.language);
                }
            }
            Message::RemoveUnmixDye(dye) => {
                if let Some(sheet) = workspace.unmix.as_mut()
                    && sheet.dyes.len() > 2
                    && dye < sheet.dyes.len()
                {
                    sheet.dyes.remove(dye);
                }
            }
            Message::ApplyUnmix => {
                let Some(sheet) = workspace.unmix.as_mut() else {
                    continue;
                };
                let Some(scene) = view.scene else {
                    continue;
                };
                let Some(dyes) = sheet.spectra(scene.base_channels()) else {
                    continue;
                };
                workspace.navigation.dialog = Dialog::None;
                commands.push(Command::UnmixChannels { dyes });
            }
            Message::ResolvePrompt(choice) => {
                workspace.prompt = None;
                if let Some(spacing) = workspace.recalibration.take() {
                    match choice {
                        PromptChoice::Convert => commands.push(Command::SetVoxelSize {
                            spacing,
                            retention: Retention::Scale,
                        }),
                        PromptChoice::Discard => commands.push(Command::SetVoxelSize {
                            spacing,
                            retention: Retention::None,
                        }),
                        _ => workspace.calibrate(view.scene.map(CalibrationSheet::of)),
                    }
                    continue;
                }
                frame.prompt = Some(choice);
            }
            Message::Window(action) => frame.window.push(action),
        }
    }
}

fn default_measure_set(scene: &grana_scene::Scene) -> Option<grana_scene::ObjectSetId> {
    scene
        .objects
        .iter()
        .find(|set| set.detected() > 0)
        .or_else(|| scene.objects.iter().next())
        .map(|set| set.id())
}

fn tracks(
    scene: Option<&grana_scene::Scene>,
    set: grana_scene::ObjectSetId,
) -> Option<&grana_object::TrackSet> {
    scene?.objects.get(set)?.tracks().map(|layer| layer.set())
}

fn dividable(
    tracks: Option<&grana_object::TrackSet>,
    parent: (u32, ObjectId),
    daughter: (u32, ObjectId),
) -> bool {
    tracks.is_some_and(|tracks| {
        daughter != parent
            && daughter.0 > parent.0
            && tracks.ends_lineage(parent)
            && tracks.begins_lineage(daughter)
    })
}

fn divisible(
    tracks: Option<&grana_object::TrackSet>,
    parent: (u32, ObjectId),
    first: (u32, ObjectId),
    second: (u32, ObjectId),
) -> bool {
    tracks.is_some_and(|tracks| tracks.can_divide(parent, first, second))
}

fn reparentable(
    tracks: Option<&grana_object::TrackSet>,
    child: (u32, ObjectId),
    parent: (u32, ObjectId),
) -> bool {
    tracks.is_some_and(|tracks| tracks.can_reparent(child, parent))
}

#[cfg(test)]
mod tests {
    use super::*;
    use grana_object::{Track, TrackId, TrackNode, TrackSet};

    fn node(time: u32, id: u32) -> TrackNode {
        TrackNode::new(time, ObjectId::new(id), [0.0, 0.0, 0.0])
    }

    fn track(id: u32, from: u32, nodes: u32) -> Track {
        Track::new(
            TrackId::new(id),
            (0..nodes)
                .map(|slot| node(from + slot, id * 100 + slot))
                .collect(),
        )
    }

    fn head(id: u32, from: u32) -> (u32, ObjectId) {
        (from, ObjectId::new(id * 100))
    }

    fn tail(id: u32, from: u32, nodes: u32) -> (u32, ObjectId) {
        (from + nodes - 1, ObjectId::new(id * 100 + nodes - 1))
    }

    fn plain() -> TrackSet {
        TrackSet::new(
            1.0,
            vec![
                track(1, 0, 4),
                track(2, 5, 3),
                track(3, 6, 2),
                track(4, 2, 3),
            ],
        )
    }

    #[test]
    fn the_first_daughter_must_start_after_the_parent_ends() {
        let tracks = plain();
        let parent = tail(1, 0, 4);
        assert!(dividable(Some(&tracks), parent, head(2, 5)));
        assert!(
            !dividable(Some(&tracks), parent, head(4, 2)),
            "a daughter starting before the parent ends is rejected"
        );
    }

    #[test]
    fn the_first_daughter_must_begin_a_lineage() {
        let linked = TrackSet::try_with_links(
            1.0,
            vec![track(1, 0, 4), track(2, 5, 3)],
            vec![grana_object::TrackLink::new(
                TrackId::new(1),
                TrackId::new(2),
                grana_object::Link::Gap,
            )],
        )
        .expect("the linked tracks assemble");
        let parent = tail(1, 0, 4);
        assert!(
            !dividable(Some(&linked), parent, head(2, 5)),
            "a daughter that already has a parent cannot divide"
        );
    }

    #[test]
    fn the_parent_must_end_a_lineage() {
        let linked = TrackSet::try_with_links(
            1.0,
            vec![track(1, 0, 4), track(2, 5, 3), track(3, 6, 2)],
            vec![grana_object::TrackLink::new(
                TrackId::new(1),
                TrackId::new(3),
                grana_object::Link::Gap,
            )],
        )
        .expect("the linked tracks assemble");
        let parent = tail(1, 0, 4);
        assert!(
            !dividable(Some(&linked), parent, head(2, 5)),
            "a parent that already divides cannot divide again"
        );
    }

    #[test]
    fn the_second_daughter_completes_a_valid_division() {
        let tracks = plain();
        let parent = tail(1, 0, 4);
        let first = head(2, 5);
        assert!(dividable(Some(&tracks), parent, first));
        assert!(
            divisible(Some(&tracks), parent, first, head(3, 6)),
            "two distinct daughters starting after the parent divide it"
        );
        assert!(
            !divisible(Some(&tracks), parent, first, first),
            "the same track cannot divide twice"
        );
    }

    #[test]
    fn a_reparent_pick_requires_an_earlier_parent() {
        let tracks = plain();
        let child = head(2, 5);
        assert!(
            reparentable(Some(&tracks), child, tail(1, 0, 4)),
            "a child adopts a parent that ends before it starts"
        );
        assert!(
            !reparentable(Some(&tracks), head(1, 0), tail(2, 5, 3)),
            "a child cannot adopt a parent that ends after it starts"
        );
    }

    #[test]
    fn a_missing_track_set_rejects_every_pick() {
        let parent = tail(1, 0, 4);
        assert!(!dividable(None, parent, head(2, 5)));
        assert!(!divisible(None, parent, head(2, 5), head(3, 6)));
        assert!(!reparentable(None, head(2, 5), parent));
    }
}
