use glam::Vec3;
use grana_object::ObjectId;
use grana_scene::Retention;
use grana_session::{Command, SessionView};
use grana_volume::Clip;

use super::{DATA_MINIMUM, Frame, data_limit};
use crate::message::{Message, UpdateAction};
use crate::panes::Panes;
use crate::prompt::{Choice as PromptChoice, Prompt};
use crate::state::{CalibrationSheet, DataTab, Recalibration, Task, UpdateRequest, Workspace};

pub fn apply(
    ui: &mut grana_ui::Ui<Message>,
    actions: Vec<Message>,
    view: &SessionView<'_>,
    panes: &mut Panes,
    workspace: &mut Workspace,
    frame: &mut Frame,
) {
    let commands = &mut frame.commands;
    let blocked = workspace.prompt.is_some();
    let queue = std::collections::VecDeque::from(actions);
    for action in queue {
        if blocked && !matches!(action, Message::ResolvePrompt(_)) {
            continue;
        }
        match action {
            Message::Noop => {}
            Message::Copy(text) => ui.copy(&text),
            Message::Command(command) => {
                if matches!(&command, Command::AddPixelClassifier { .. })
                    && let Some(scene) = view.scene
                {
                    let radius = (3.0 * scene.dataset.voxel_size().min_element()).max(0.1);
                    workspace.pixel = Some(crate::state::PixelBrush {
                        channel: scene.channels.len(),
                        class: crate::state::PixelBrushClass::Class(0),
                        radius,
                    });
                    workspace.mask = None;
                    workspace.seed = None;
                    workspace.annotation_tool = None;
                    workspace.annotation_pending = None;
                    workspace.annotation_extra = None;
                    workspace.annotation_draft.clear();
                    workspace.spot = None;
                    workspace.switch_task(Task::Edit);
                }
                let busy = view.io.loading.is_some()
                    && matches!(
                        command,
                        Command::OpenImage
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
            Message::SetTask(task) => {
                if task.available(view.access.author()) {
                    workspace.switch_task(task);
                    if task == Task::View {
                        workspace.plate_open = false;
                    }
                }
            }
            Message::ShowData(tab) => workspace.show_data(tab),
            Message::SetDataOpen(open) => workspace.data_open = open,
            Message::SetDataHeight(value) => {
                let limit = data_limit(ui.size());
                workspace.data_height = (workspace.data_height + value).clamp(DATA_MINIMUM, limit);
            }
            Message::SetCompose(tab) => workspace.compose_tab = tab,
            Message::SetPlate(open) => {
                workspace.plate_open = open && view.plate.is_some();
                if workspace.plate_open {
                    workspace.switch_task(Task::View);
                }
            }
            Message::ToggleClip => {
                let Some(scene) = view.scene else {
                    continue;
                };
                let clip = if scene.clip.enabled() {
                    Clip::none()
                } else {
                    Clip::new(Vec3::X, 0.0)
                };
                commands.push(Command::SetClip(clip));
            }
            Message::SetLanguage(language) => workspace.language = language,
            Message::SetAutosave(autosave) => workspace.settings.autosave = autosave,
            Message::SetBudget(budget) => workspace.settings.budget = budget,
            Message::SetRemoteField { field, value } => {
                field.set(&mut workspace.settings.remote, value);
            }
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
            Message::SetSettings(tab) => match tab {
                Some(tab) => {
                    workspace.settings.open = true;
                    workspace.settings.tab = tab;
                    workspace.export_panel.open = false;
                }
                None => workspace.settings.open = false,
            },
            Message::SetExportPanel(tab) => match tab {
                Some(tab) => {
                    workspace.export_panel.open = true;
                    workspace.export_panel.tab = tab;
                    workspace.settings.open = false;
                }
                None => workspace.export_panel.open = false,
            },
            Message::SetExportSet(set) => workspace.export_panel.set = Some(set),
            Message::SetExportMeshEvery(every) => workspace.export_panel.mesh_every = every,
            Message::ToggleSidebar => workspace.sidebar_hidden = !workspace.sidebar_hidden,
            Message::ToggleImmersion => {
                if view.scene.is_some() && workspace.viewport_active() {
                    workspace.immersive = !workspace.immersive;
                }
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
                workspace.show_data(DataTab::Relations);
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
            Message::SetBooleanOther { set, other } => {
                workspace.boolean.insert(set, other);
            }
            Message::LocateMorphChild { set, object, frame } => {
                if view.scene.is_some_and(|scene| scene.time() != frame) {
                    commands.push(Command::SetTime(frame));
                }
                commands.push(Command::Select(Some(grana_scene::Selection {
                    set,
                    item: grana_scene::Item::Object(object),
                })));
                if let Some(scene) = view.scene {
                    crate::fitting::focus_object(
                        scene,
                        set,
                        frame,
                        object,
                        panes.focus(),
                        panes.focused_pane_mut().camera_mut(),
                        workspace,
                    );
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
            Message::BeginRemote => workspace.remote_open = true,
            Message::CancelRemote => workspace.remote_open = false,
            Message::OpenRemote(url) => {
                workspace.remote_open = false;
                if view.io.loading.is_none() {
                    commands.push(Command::OpenRemote(url));
                }
            }
            Message::BeginBatchRemote => workspace.batch_remote_open = true,
            Message::CancelBatchRemote => workspace.batch_remote_open = false,
            Message::AddBatchRemote(url) => {
                workspace.batch_remote_open = false;
                commands.push(Command::AddBatchRemote(url));
            }
            Message::SetPlaying(playing) => {
                workspace.playback.playing = playing;
                if playing {
                    workspace.playback.previewing = false;
                }
            }
            Message::SetPreviewing(previewing) => {
                workspace.playback.previewing = previewing;
                if previewing {
                    workspace.playback.playing = false;
                }
            }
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
            Message::SetJoin(join) => {
                workspace.cancel_lineage();
                workspace.join = join;
            }
            Message::SetDivide(parent) => {
                workspace.cancel_lineage();
                workspace.divide = parent;
            }
            Message::PickDivide { set, daughter } => {
                let Some(parent) = workspace.divide else {
                    continue;
                };
                let valid = match workspace.divide_daughters.as_slice() {
                    [] => dividable(tracks(view.scene, set), parent, daughter),
                    [first] => divisible(tracks(view.scene, set), parent, *first, daughter),
                    _ => false,
                };
                if !valid {
                    continue;
                }
                workspace.divide_daughters.push(daughter);
                if workspace.divide_daughters.len() == 2 {
                    let first = workspace.divide_daughters[0];
                    let second = workspace.divide_daughters[1];
                    commands.push(Command::DivideTracks {
                        set,
                        parent,
                        first,
                        second,
                    });
                    workspace.cancel_lineage();
                }
            }
            Message::SetMerge(child) => {
                workspace.cancel_lineage();
                workspace.merge = child;
            }
            Message::PickMerge { set, parent } => {
                let Some(child) = workspace.merge else {
                    continue;
                };
                if parent == child
                    || parent.0 >= child.0
                    || workspace.merge_parents.contains(&parent)
                {
                    continue;
                }
                workspace.merge_parents.push(parent);
                if workspace.merge_parents.len() == 2 {
                    let first = workspace.merge_parents[0];
                    let second = workspace.merge_parents[1];
                    commands.push(Command::MergeTracks {
                        set,
                        first,
                        second,
                        child,
                    });
                    workspace.cancel_lineage();
                }
            }
            Message::SetReparent(child) => {
                workspace.cancel_lineage();
                workspace.reparent = child;
            }
            Message::PickReparent { set, parent } => {
                let Some(child) = workspace.reparent else {
                    continue;
                };
                if !reparentable(tracks(view.scene, set), child, parent) {
                    continue;
                }
                workspace.reparent = None;
                workspace.divide_daughters.clear();
                commands.push(Command::ReparentTrack { set, child, parent });
            }
            Message::CancelLineage => workspace.cancel_lineage(),
            Message::SetSeed(seed) => {
                if seed.is_some() {
                    workspace.switch_task(Task::Analyze);
                }
                workspace.seed = seed;
                if seed.is_some() {
                    workspace.annotation_tool = None;
                    workspace.annotation_pending = None;
                    workspace.annotation_extra = None;
                    workspace.annotation_draft.clear();
                    workspace.mask = None;
                    workspace.pixel = None;
                    workspace.filament = None;
                    workspace.spine = None;
                    workspace.spot = None;
                }
            }
            Message::ArmFilament(set) => {
                let object = view.scene.and_then(|scene| {
                    scene.selection().and_then(|selection| {
                        (selection.set == set)
                            .then_some(selection.item)
                            .and_then(|item| match item {
                                grana_scene::Item::Object(id) => scene
                                    .objects
                                    .get(set)
                                    .and_then(|object| object.frame_handle(scene.time()))
                                    .and_then(|frame| frame.index_of(id)),
                                grana_scene::Item::Track(_) => None,
                            })
                    })
                });
                let radius = view.scene.map_or(1.0, |scene| {
                    (2.0 * scene.dataset.voxel_size().min_element()).max(0.05)
                });
                let empty = view.scene.is_some_and(|scene| {
                    scene
                        .objects
                        .get(set)
                        .is_some_and(|object| object.detected() == 0)
                });
                let mut editor = crate::state::FilamentEditor::new(set, object);
                editor.radius = radius;
                if empty {
                    editor.tool = crate::state::FilamentTool::Draw;
                }
                workspace.filament = Some(editor);
                workspace.filament_branch = None;
                workspace.filament_draft.clear();
                workspace.filament_attach = None;
                workspace.spine = None;
                workspace.spot = None;
                workspace.mask = None;
                workspace.pixel = None;
                workspace.seed = None;
                workspace.annotation_tool = None;
                workspace.annotation_pending = None;
                workspace.annotation_extra = None;
                workspace.annotation_draft.clear();
                workspace.switch_task(Task::Edit);
            }
            Message::DisarmFilament => {
                workspace.filament = None;
                workspace.filament_branch = None;
                workspace.filament_draft.clear();
                workspace.filament_attach = None;
            }
            Message::SetFilamentTool(index) => {
                if let Some(editor) = workspace.filament.as_mut()
                    && let Some(tool) = crate::state::FilamentTool::ALL.get(index).copied()
                    && editor.tool != tool
                {
                    editor.tool = tool;
                    editor.cancel_pending();
                    editor.hover = None;
                    workspace.filament_draft.clear();
                    workspace.filament_attach = None;
                }
            }
            Message::SetFilamentRadius(value) => {
                if let Some(editor) = workspace.filament.as_mut() {
                    editor.radius = value.clamp(0.05, 50.0);
                }
            }
            Message::FinishFilamentDraft => {
                let Some(editor) = workspace.filament else {
                    continue;
                };
                if !editor.tool.drawing() {
                    continue;
                }
                let points = std::mem::take(&mut workspace.filament_draft);
                let attach = workspace.filament_attach.take();
                let time = view.scene.map_or(0, |scene| scene.time());
                let edit = match attach {
                    Some((anchor, at)) => grana_object::FilamentEdit::draw_branch(
                        time,
                        anchor,
                        at,
                        points.clone(),
                        editor.radius,
                    ),
                    None => grana_object::FilamentEdit::draw(time, points.clone(), editor.radius),
                };
                match edit {
                    Ok(edit) => {
                        commands.push(Command::EditFilament {
                            set: editor.set,
                            edit,
                        });
                        workspace.filament_branch = None;
                        if attach.is_none()
                            && let Some(editor) = workspace.filament.as_mut()
                        {
                            editor.object = None;
                        }
                    }
                    Err(_) => {
                        workspace.filament_draft = points;
                        workspace.filament_attach = attach;
                    }
                }
            }
            Message::CancelFilamentDraft => {
                workspace.filament_draft.clear();
                workspace.filament_attach = None;
            }
            Message::SelectFilamentBranch {
                set,
                object,
                branch,
            } => {
                let index = view.scene.and_then(|scene| {
                    scene
                        .objects
                        .get(set)
                        .and_then(|held| held.frame_handle(scene.time()))
                        .and_then(|frame| frame.index_of(object))
                });
                match workspace.filament.as_mut() {
                    Some(editor) if editor.set == set => {
                        editor.object = index;
                        editor.cancel_pending();
                        editor.hover = None;
                    }
                    _ => {
                        workspace.filament = Some(crate::state::FilamentEditor::new(set, index));
                        workspace.spot = None;
                        workspace.mask = None;
                        workspace.pixel = None;
                        workspace.seed = None;
                        workspace.annotation_tool = None;
                        workspace.annotation_pending = None;
                        workspace.annotation_extra = None;
                        workspace.annotation_draft.clear();
                    }
                }
                workspace.filament_branch = Some((set, object, branch));
                if view.scene.is_some_and(|scene| {
                    scene.selection()
                        != Some(grana_scene::Selection {
                            set,
                            item: grana_scene::Item::Object(object),
                        })
                }) {
                    commands.push(Command::Select(Some(grana_scene::Selection {
                        set,
                        item: grana_scene::Item::Object(object),
                    })));
                }
            }
            Message::CancelFilamentPending => {
                if let Some(editor) = workspace.filament.as_mut() {
                    editor.cancel_pending();
                }
            }
            Message::ArmSpine(set) => {
                workspace.spine = Some(crate::state::SpineEditor::new(set));
                workspace.filament = None;
                workspace.filament_branch = None;
                workspace.mask = None;
                workspace.pixel = None;
                workspace.seed = None;
                workspace.annotation_tool = None;
                workspace.annotation_pending = None;
                workspace.annotation_extra = None;
                workspace.annotation_draft.clear();
                workspace.spot = None;
                workspace.switch_task(Task::Edit);
            }
            Message::DisarmSpine => workspace.spine = None,
            Message::ArmSpot(set) => {
                let radius = view.scene.map_or(1.0, |scene| {
                    (2.0 * scene.dataset.voxel_size().min_element()).max(0.05)
                });
                workspace.spot = Some(crate::state::SpotEditor::new(set, radius));
                workspace.filament = None;
                workspace.filament_branch = None;
                workspace.mask = None;
                workspace.pixel = None;
                workspace.seed = None;
                workspace.spine = None;
                workspace.annotation_tool = None;
                workspace.annotation_pending = None;
                workspace.annotation_extra = None;
                workspace.annotation_draft.clear();
                workspace.switch_task(Task::Edit);
            }
            Message::DisarmSpot => workspace.spot = None,
            Message::SetSpotTool(index) => {
                if let Some(editor) = workspace.spot.as_mut()
                    && let Some(tool) = crate::state::SpotTool::ALL.get(index).copied()
                    && editor.tool != tool
                {
                    editor.tool = tool;
                    editor.anchor = None;
                }
            }
            Message::SetSpotRadius(value) => {
                if let Some(editor) = workspace.spot.as_mut() {
                    editor.radius = value.clamp(0.05, 50.0);
                }
            }
            Message::ArmMask(set) => {
                let radius = view.scene.map_or(1.0, |scene| {
                    (3.0 * scene.dataset.voxel_size().min_element()).max(0.1)
                });
                workspace.mask = Some(crate::state::MaskBrush {
                    set,
                    tool: crate::state::MaskBrushTool::Brush,
                    radius,
                    tolerance: 0.05,
                });
                workspace.pixel = None;
                workspace.seed = None;
                workspace.annotation_tool = None;
                workspace.annotation_pending = None;
                workspace.annotation_extra = None;
                workspace.annotation_draft.clear();
                workspace.filament = None;
                workspace.spine = None;
                workspace.spot = None;
                workspace.switch_task(Task::Edit);
            }
            Message::DisarmMask => workspace.mask = None,
            Message::SetMaskTool(index) => {
                if let Some(brush) = workspace.mask.as_mut()
                    && let Some(tool) = crate::state::MaskBrushTool::ALL.get(index).copied()
                {
                    brush.tool = tool;
                }
            }
            Message::SetMaskRadius(value) => {
                if let Some(brush) = workspace.mask.as_mut() {
                    brush.radius = value.clamp(0.05, 50.0);
                }
            }
            Message::SetMaskTolerance(value) => {
                if let Some(brush) = workspace.mask.as_mut() {
                    brush.tolerance = value.clamp(0.0, 1.0);
                }
            }
            Message::ArmPixel { channel } => {
                let radius = view.scene.map_or(1.0, |scene| {
                    (3.0 * scene.dataset.voxel_size().min_element()).max(0.1)
                });
                workspace.pixel = Some(crate::state::PixelBrush {
                    channel,
                    class: crate::state::PixelBrushClass::Class(0),
                    radius,
                });
                workspace.mask = None;
                workspace.seed = None;
                workspace.annotation_tool = None;
                workspace.annotation_pending = None;
                workspace.annotation_extra = None;
                workspace.annotation_draft.clear();
                workspace.filament = None;
                workspace.spine = None;
                workspace.spot = None;
                workspace.switch_task(Task::Edit);
            }
            Message::DisarmPixel => workspace.pixel = None,
            Message::SetPixelClass(index) => {
                if let Some(brush) = workspace.pixel.as_mut() {
                    let classes = view
                        .scene
                        .and_then(|scene| {
                            scene
                                .derived()
                                .get(brush.channel.checked_sub(scene.base_channels())?)
                        })
                        .and_then(|entry| entry.spec().operation().pixel_classifier())
                        .map_or(0, |classifier| classifier.classes().len());
                    brush.class = if index < classes {
                        crate::state::PixelBrushClass::Class(index as u32)
                    } else {
                        crate::state::PixelBrushClass::Erase
                    };
                }
            }
            Message::SetPixelRadius(value) => {
                if let Some(brush) = workspace.pixel.as_mut() {
                    brush.radius = value.clamp(0.05, 50.0);
                }
            }
            Message::SetPixelClassName { channel, text } => {
                workspace.pixel_class_name.insert(channel, text);
            }
            Message::AddPixelClass { channel } => {
                let name = workspace
                    .pixel_class_name
                    .get(&channel)
                    .map(|text| text.trim().to_string())
                    .unwrap_or_default();
                if !name.is_empty() {
                    commands.push(Command::AddPixelClass { channel, name });
                    workspace.pixel_class_name.remove(&channel);
                }
            }
            Message::SetAnnotationTool(tool) => {
                if workspace.annotation_tool != tool {
                    workspace.annotation_tool = tool;
                    workspace.annotation_pending = None;
                    workspace.annotation_extra = None;
                    workspace.annotation_draft.clear();
                    if tool.is_some() {
                        workspace.seed = None;
                        workspace.mask = None;
                        workspace.pixel = None;
                        workspace.filament = None;
                        workspace.spine = None;
                        workspace.spot = None;
                        workspace.switch_task(Task::Edit);
                    }
                }
            }
            Message::FinishAnnotationDraft => {
                let tool = workspace.annotation_tool;
                let points = std::mem::take(&mut workspace.annotation_draft);
                let valid = match tool {
                    Some(crate::state::AnnotationTool::Polyline) => {
                        grana_scene::AnnotationKind::try_polyline(points.clone()).is_some()
                    }
                    Some(crate::state::AnnotationTool::Contour) => {
                        grana_scene::AnnotationKind::try_contour(points.clone()).is_some()
                    }
                    _ => false,
                };
                match (valid, tool) {
                    (true, Some(crate::state::AnnotationTool::Polyline)) => {
                        workspace.annotation_tool = None;
                        commands.push(Command::AddPolyline { points });
                    }
                    (true, Some(crate::state::AnnotationTool::Contour)) => {
                        workspace.annotation_tool = None;
                        commands.push(Command::AddContour { points });
                    }
                    _ => workspace.annotation_draft = points,
                }
            }
            Message::CancelAnnotationDraft => {
                workspace.annotation_draft.clear();
                workspace.annotation_pending = None;
                workspace.annotation_extra = None;
            }
            Message::SetClassifierFeatures { set, features } => {
                workspace.classifier.insert(set, features);
            }
            Message::SetLabelName { set, text } => {
                workspace.label_name.insert(set, text);
            }
            Message::AddManualLabel { set } => {
                let name = workspace
                    .label_name
                    .get(&set)
                    .map(|text| text.trim().to_string())
                    .unwrap_or_default();
                if !name.is_empty()
                    && view
                        .scene
                        .is_some_and(|scene| scene.objects.get(set).is_some())
                {
                    commands.push(Command::AddManualLabel { set, name });
                    workspace.label_name.remove(&set);
                }
            }
            Message::FitView => {
                workspace.flight = None;
                if let Some(scene) = view.scene {
                    let pane = panes.focused_pane_mut();
                    let aspect = pane.stage().aspect();
                    crate::fitting::fit_camera(scene, pane.camera_mut(), aspect);
                }
            }
            Message::ToggleGallery => {
                panes.set_gallery(!panes.gallery());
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
                workspace.calibration = view.scene.map(crate::state::CalibrationSheet::of);
            }
            Message::SetVoxelField { axis, text } => {
                if axis >= 3 {
                    continue;
                }
                if workspace.calibration.is_none() {
                    workspace.calibration = view.scene.map(crate::state::CalibrationSheet::of);
                }
                if let Some(sheet) = workspace.calibration.as_mut() {
                    sheet.fields[axis] = text;
                }
            }
            Message::SetIntervalField { text } => {
                if workspace.calibration.is_none() {
                    workspace.calibration = view.scene.map(crate::state::CalibrationSheet::of);
                }
                if let Some(sheet) = workspace.calibration.as_mut() {
                    sheet.interval_field = text;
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
                let Some(interval) = crate::state::interval_value(&sheet.interval_field) else {
                    continue;
                };
                sheet.open = false;
                let Some(scene) = view.scene else {
                    continue;
                };
                let spacing_changed = spacing != scene.dataset.spacing();
                let interval_changed = interval != scene.dataset.frame_interval();
                if !spacing_changed && !interval_changed {
                    continue;
                }
                if spacing_changed && let Some(block) = scene.recalibration_block(spacing) {
                    workspace.recalibration = Some(Recalibration { spacing, interval });
                    workspace.prompt = Some(Prompt::Recalibrate {
                        held: block.work().to_string(),
                        blocked: block.blocked().map(str::to_string),
                    });
                } else {
                    commands.push(Command::SetCalibration {
                        spacing,
                        frame_interval: interval,
                        retention: Retention::Results,
                    });
                }
            }
            Message::DismissCalibration => {
                if let Some(sheet) = workspace.calibration.as_mut() {
                    sheet.open = false;
                }
            }
            Message::BeginFormula => {
                if let Some(set) = view.measure.set() {
                    workspace.formula = Some(crate::state::FormulaSheet::of(set));
                }
            }
            Message::CancelFormula => {
                if let Some(sheet) = workspace.formula.as_mut() {
                    sheet.open = false;
                }
            }
            Message::SetFormulaName(text) => {
                if let Some(sheet) = workspace.formula.as_mut() {
                    sheet.label = text;
                }
            }
            Message::SetFormulaKey(text) => {
                if let Some(sheet) = workspace.formula.as_mut() {
                    sheet.key = text;
                }
            }
            Message::SetFormulaExpression(text) => {
                if let Some(sheet) = workspace.formula.as_mut() {
                    sheet.expression = text;
                }
            }
            Message::RemoveFormulaColumn(index) => {
                if let Some(sheet) = workspace.formula.as_ref() {
                    commands.push(Command::RemoveFormulaColumn {
                        set: sheet.set,
                        index,
                    });
                }
            }
            Message::ApplyFormula => {
                let Some(sheet) = workspace.formula.as_mut() else {
                    continue;
                };
                if view
                    .scene
                    .is_some_and(|scene| scene.objects.get(sheet.set).is_some())
                {
                    commands.push(Command::AddFormulaColumn {
                        set: sheet.set,
                        label: sheet.label.trim().to_string(),
                        key: sheet.key.trim().to_string(),
                        expression: sheet.expression.trim().to_string(),
                    });
                }
                sheet.open = false;
            }
            Message::BeginUnmix => {
                workspace.unmix = view
                    .scene
                    .map(|scene| crate::state::UnmixSheet::of(scene, workspace.language));
            }
            Message::CancelUnmix => {
                if let Some(sheet) = workspace.unmix.as_mut() {
                    sheet.open = false;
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
                let base = scene.base_channels();
                let named = sheet.dyes.iter().all(|row| !row.name.trim().is_empty())
                    && !sheet.dyes.iter().enumerate().any(|(index, row)| {
                        sheet.dyes[..index]
                            .iter()
                            .any(|earlier| earlier.name.trim() == row.name.trim())
                    });
                let parsed = sheet
                    .dyes
                    .iter()
                    .map(|row| {
                        let spectra = row
                            .fields
                            .iter()
                            .map(|text| text.trim().parse::<f32>().ok())
                            .collect::<Option<Vec<f32>>>()?;
                        (spectra.len() == base && spectra.iter().all(|value| value.is_finite()))
                            .then(|| (row.name.trim().to_string(), spectra))
                    })
                    .collect::<Option<Vec<_>>>();
                let Some(dyes) = parsed else {
                    continue;
                };
                if !(named && dyes.len() >= 2 && dyes.len() <= base) {
                    continue;
                }
                sheet.open = false;
                commands.push(Command::UnmixChannels { dyes });
            }
            Message::FigureAddView(name) => {
                if view.views.iter().any(|saved| saved.name == name) {
                    edit_figure(commands, view, |figure| {
                        if figure.panels.len() < grana_board::MAX_PANELS {
                            figure.panels.push(grana_board::Panel {
                                title: name.clone(),
                                kind: grana_board::PanelKind::View { view: name.clone() },
                            });
                        }
                    });
                }
            }
            Message::FigureAddPlot => {
                edit_figure(commands, view, |figure| {
                    if figure.panels.len() < grana_board::MAX_PANELS {
                        figure.panels.push(grana_board::Panel {
                            title: String::new(),
                            kind: grana_board::PanelKind::Plot,
                        });
                    }
                });
            }
            Message::FigureAddComparison => {
                edit_figure(commands, view, |figure| {
                    if figure.panels.len() < grana_board::MAX_PANELS {
                        figure.panels.push(grana_board::Panel {
                            title: String::new(),
                            kind: grana_board::PanelKind::Comparison {
                                metric: workspace.comparison_metric.clone(),
                                axis: match workspace.comparison_axis {
                                    crate::state::ComparisonAxis::Conditions => {
                                        grana_board::Axis::Conditions
                                    }
                                    crate::state::ComparisonAxis::Frames => {
                                        grana_board::Axis::Frames
                                    }
                                },
                                group: workspace.comparison_group.clone(),
                                key: workspace.comparison_key.clone(),
                            },
                        });
                    }
                });
            }
            Message::FigureAddNote => {
                edit_figure(commands, view, |figure| {
                    if figure.panels.len() < grana_board::MAX_PANELS {
                        figure.panels.push(grana_board::Panel {
                            title: String::new(),
                            kind: grana_board::PanelKind::Note {
                                text: String::new(),
                            },
                        });
                    }
                });
            }
            Message::FigureRemovePanel(index) => {
                edit_figure(commands, view, |figure| {
                    if index < figure.panels.len() {
                        figure.panels.remove(index);
                    }
                });
            }
            Message::FigureMovePanel { index, up } => {
                edit_figure(commands, view, |figure| {
                    let target = if up {
                        index.checked_sub(1)
                    } else {
                        Some(index + 1).filter(|target| *target < figure.panels.len())
                    };
                    if let Some(target) = target
                        && index < figure.panels.len()
                    {
                        figure.panels.swap(index, target);
                    }
                });
            }
            Message::FigureSetTitle(title) => {
                edit_figure(commands, view, |figure| figure.title = title);
            }
            Message::FigureSetColumns(columns) => {
                if (1..=usize::from(grana_board::MAX_COLUMNS)).contains(&columns) {
                    edit_figure(commands, view, |figure| figure.columns = columns as u8);
                }
            }
            Message::FigureSetScaleEnabled(enabled) => {
                edit_figure(commands, view, |figure| figure.scale.enabled = enabled);
            }
            Message::FigureSetScaleLength(length) => {
                edit_figure(commands, view, |figure| figure.scale.length = length);
            }
            Message::FigureSetLegendEnabled(enabled) => {
                edit_figure(commands, view, |figure| figure.legend.enabled = enabled);
            }
            Message::FigureSetPanelTitle { index, title } => {
                edit_figure(commands, view, |figure| {
                    if let Some(panel) = figure.panels.get_mut(index) {
                        panel.title = title;
                    }
                });
            }
            Message::FigureSetPanelNote { index, text } => {
                edit_figure(commands, view, |figure| {
                    if let Some(panel) = figure.panels.get_mut(index)
                        && let grana_board::PanelKind::Note { text: held } = &mut panel.kind
                    {
                        *held = text;
                    }
                });
            }
            Message::DismissModal => {
                if workspace.settings.open {
                    workspace.settings.open = false;
                } else if workspace.export_panel.open {
                    workspace.export_panel.open = false;
                } else if workspace
                    .calibration
                    .as_ref()
                    .is_some_and(|sheet| sheet.open)
                {
                    if let Some(sheet) = workspace.calibration.as_mut() {
                        sheet.open = false;
                    }
                } else if workspace.unmix.as_ref().is_some_and(|sheet| sheet.open) {
                    if let Some(sheet) = workspace.unmix.as_mut() {
                        sheet.open = false;
                    }
                } else if workspace.formula.as_ref().is_some_and(|sheet| sheet.open) {
                    if let Some(sheet) = workspace.formula.as_mut() {
                        sheet.open = false;
                    }
                } else if workspace.batch_remote_open {
                    workspace.batch_remote_open = false;
                } else if workspace.remote_open {
                    workspace.remote_open = false;
                } else if workspace.prompt.is_some() {
                    workspace.prompt = None;
                    frame.prompt = Some(crate::prompt::Choice::Cancel);
                }
            }
            Message::ResolvePrompt(choice) => {
                workspace.prompt = None;
                if let Some(change) = workspace.recalibration.take() {
                    match choice {
                        PromptChoice::Convert => commands.push(Command::SetCalibration {
                            spacing: change.spacing,
                            frame_interval: change.interval,
                            retention: Retention::Scale,
                        }),
                        PromptChoice::Discard => commands.push(Command::SetCalibration {
                            spacing: change.spacing,
                            frame_interval: change.interval,
                            retention: Retention::None,
                        }),
                        _ => workspace.calibration = view.scene.map(CalibrationSheet::of),
                    }
                    continue;
                }
                frame.prompt = Some(choice);
            }
            Message::Window(action) => frame.window.push(action),
        }
    }
}

fn edit_figure(
    commands: &mut Vec<Command>,
    view: &SessionView<'_>,
    edit: impl FnOnce(&mut grana_board::Figure),
) {
    let mut figure = view.figure.clone();
    edit(&mut figure);
    if figure.valid() {
        commands.push(Command::SetFigure(figure));
    }
}

pub(super) fn default_measure_set(scene: &grana_scene::Scene) -> Option<grana_scene::ObjectSetId> {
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
