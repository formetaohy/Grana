use super::*;
use grana_i18n::what::What;

use grana_scene::SegmentParams;

use super::edit::{MaskPaint, SurfaceEditRequest};

use grana_i18n::notice::Notice;
pub(super) struct Recording {
    edit: Edit,
    undo: Undo,
    hash: u64,
    analyses: usize,
}

fn absorb(transfer: Transfer, effects: &mut Effects) {
    if let Transfer::Held(held) = transfer {
        effects.held = held;
    }
}

impl Session {
    pub fn execute(&mut self, command: Command) -> Effects {
        if !self.access().permits(&command) {
            self.notices
                .say(Message::info(Notice::ViewerShowsRecordedAnalysisChange));
            return Effects {
                repaint: true,
                ..Effects::default()
            };
        }
        self.settle_measure();
        match command {
            Command::Undo => return self.undo(),
            Command::Redo => return self.redo(),
            _ => {}
        }
        let recording = self.begin_edit(&command);
        let mut effects = Effects::default();
        match command {
            Command::OpenAny => effects.open_any = true,
            Command::OpenDataset => effects.open_dataset = true,
            Command::OpenImage => effects.open_image = true,
            Command::OpenTiles => effects.open_tiles = true,
            Command::OpenPath(path) => absorb(self.open_path(path), &mut effects),
            Command::OpenRemote(url) => absorb(self.begin_remote(url), &mut effects),
            Command::OpenRecent(index) => absorb(self.open_recent(index), &mut effects),
            Command::RecoverAnalysis => self.recover(),
            Command::DiscardAnalysis => {
                self.discard_recovery();
            }
            Command::DismissNotice => {
                self.notices.dismiss();
                effects.repaint = true;
            }
            Command::OpenProject => effects.open_project = true,
            Command::OpenPackage => effects.open_package = true,
            Command::SaveProject => effects.save_project = Some(false),
            Command::SaveProjectAs => effects.save_project = Some(true),
            Command::SaveSnapshot => effects.snapshot = true,
            Command::SaveFigure => effects.figure = true,
            Command::SaveFigurePlate(format) => effects.figure_plate = Some(format),
            Command::SetFigure(figure) => {
                assert!(figure.valid(), "a figure command carries a valid figure");
                self.document.figure = figure;
            }
            Command::SaveLineage => effects.lineage = true,
            Command::SaveChart => effects.chart = true,
            Command::SaveComparison => effects.comparison = true,
            Command::SetTime(time) => self.set_time(time),
            Command::SelectSeries(index) => {
                absorb(self.select_series(index), &mut effects);
            }
            Command::SelectField(index) => {
                absorb(self.select_field(index), &mut effects);
            }
            Command::Select(selection) => {
                if let Some(scene) = self.document.scene.as_mut() {
                    scene.select(selection);
                }
            }
            Command::ToggleSelect(selection) => {
                if let Some(scene) = self.document.scene.as_mut() {
                    scene.toggle_select(selection);
                }
            }
            Command::AddObject(kind) => {
                if let Some(scene) = self.document.scene.as_mut() {
                    let channel = scene.selected;
                    scene.add_object(kind, channel);
                }
            }
            Command::AddComponents { channel } => self.add_components(channel),
            Command::AddSegment => {
                if let Some(scene) = self.document.scene.as_mut() {
                    let channel = scene.selected;
                    let depth = scene.dataset.extent().z();
                    scene.add_segment(channel, SegmentParams::new(depth));
                }
            }
            Command::SetSegment { set, params } => {
                let changed = self
                    .document
                    .scene
                    .as_mut()
                    .and_then(|scene| scene.objects.get_mut(set))
                    .is_some_and(|object| object.set_segment_params(params));
                if changed {
                    self.notices
                        .say(Message::info(Notice::DetectObjectSetApplyNew2));
                }
            }
            Command::AddMaskChannel { set } => self.add_mask_channel(set),
            Command::AddSetDistanceChannel { set } => self.add_set_distance_channel(set),
            Command::AddDistanceChannel { source } => self.add_distance_channel(source),
            Command::SetDistanceChannel {
                channel,
                max_distance,
            } => self.set_distance_channel(channel, max_distance),
            Command::AddRestoreChannel {
                source,
                psf,
                iterations,
            } => {
                self.add_restore_channel(source, psf, iterations);
            }
            Command::AddSmoothChannel { source, sigma } => {
                self.add_smooth_channel(source, sigma);
            }
            Command::AddThresholdChannel { source, threshold } => {
                self.add_threshold_channel(source, threshold);
            }
            Command::AddMedianChannel { source, radius } => {
                self.add_median_channel(source, radius);
            }
            Command::AddMorphologyChannel {
                source,
                kind,
                radius,
            } => {
                self.add_morphology_channel(source, kind, radius);
            }
            Command::AddEnhanceChannel {
                source,
                kind,
                sigma,
            } => {
                self.add_enhance_channel(source, kind, sigma);
            }
            Command::AddBackgroundChannel { source, radius } => {
                self.add_background_channel(source, radius);
            }
            Command::AddRatioChannel {
                numerator,
                denominator,
            } => self.add_ratio_channel(numerator, denominator),
            Command::AddArithmeticChannel { terms, offset } => {
                self.add_arithmetic_channel(terms, offset);
            }
            Command::AddBooleanChannel { operator, channels } => {
                self.add_boolean_channel(operator, channels);
            }
            Command::AddBleachChannel { source } => self.add_bleach_channel(source),
            Command::AddPluginChannel {
                source,
                pinned,
                params,
            } => self.add_plugin_channel(source, pinned, params),
            Command::AddPixelClassifier { source } => self.add_pixel_classifier(source),
            Command::PaintPixelStroke {
                channel,
                frame,
                class,
                radius,
                points,
            } => self.paint_pixel_stroke(channel, frame, class, radius, points),
            Command::ClearPixelStrokes { channel } => self.clear_pixel_strokes(channel),
            Command::SetPixelClassifierChannels { channel, channels } => {
                self.set_pixel_classifier_channels(channel, channels);
            }
            Command::SetPixelClassifierSigma { channel, sigma } => {
                self.set_pixel_classifier_sigma(channel, sigma);
            }
            Command::AddPixelClass { channel, name } => self.add_pixel_class(channel, name),
            Command::SetPixelTarget { channel, target } => self.set_pixel_target(channel, target),
            Command::SetPixelOutput { channel, output } => self.set_pixel_output(channel, output),
            Command::TrainPixelClassifier { channel, fresh } => {
                self.train_pixel_classifier(channel, fresh);
            }
            Command::ExportPixelClassifier { channel } => {
                self.export_pixel_classifier(channel);
            }
            Command::ImportPixelClassifier { channel } => {
                self.import_pixel_classifier(channel);
            }
            Command::ApplyPluginTransform {
                set,
                pinned,
                params,
            } => self.apply_plugin_transform(set, pinned, params),
            Command::InstallPlugin => {
                self.choose_install_plugin();
                effects.repaint = true;
            }
            Command::RemovePlugin { name } => {
                self.remove_plugin(&name);
                effects.repaint = true;
            }
            Command::UnmixChannels { dyes } => self.add_unmixed_channels(dyes),
            Command::SetSmoothChannel { channel, sigma } => {
                self.set_smooth_channel(channel, sigma);
            }
            Command::SetThresholdChannel { channel, threshold } => {
                self.set_threshold_channel(channel, threshold);
            }
            Command::SetMedianChannel { channel, radius } => {
                self.set_median_channel(channel, radius);
            }
            Command::SetMorphologyChannel { channel, radius } => {
                self.set_morphology_channel(channel, radius);
            }
            Command::SetEnhanceChannel { channel, sigma } => {
                self.set_enhance_channel(channel, sigma);
            }
            Command::SetBackgroundChannel { channel, radius } => {
                self.set_background_channel(channel, radius);
            }
            Command::SetRatioChannel {
                channel,
                denominator,
            } => self.set_ratio_channel(channel, denominator),
            Command::SetArithmeticChannel {
                channel,
                terms,
                offset,
            } => self.set_arithmetic_channel(channel, terms, offset),
            Command::SetBooleanChannel {
                channel,
                operator,
                channels,
            } => self.set_boolean_channel(channel, operator, channels),
            Command::SetPluginChannel { channel, params } => {
                self.set_plugin_channel(channel, params);
            }
            Command::CalibratePsf {
                source,
                threshold,
                separation,
            } => self.begin_calibration(source, threshold, separation),
            Command::SetRestore {
                channel,
                psf,
                iterations,
            } => self.set_restore_channel(channel, psf, iterations),
            Command::ExportPsf { channel } => self.export_psf(channel),
            Command::ImportRestorePsf { channel } => self.import_restore_psf(channel),
            Command::AddRestoreFromPsf { source } => self.add_restore_from_psf(source),
            Command::RemoveDerivedChannel { channel } => self.remove_derived_channel(channel),
            Command::ImportLabels { label } => self.import_labels(&label),
            Command::ImportTable { set } => {
                self.choose_import_table(set);
                effects.repaint = true;
            }
            Command::ImportTracks => self.choose_import_tracks(),
            Command::ImportTrackMate => self.choose_import_trackmate(),
            Command::ImportLocalizations => self.choose_import_localizations(),
            Command::DetectLocalizations => {
                self.detect_localizations();
            }
            Command::RenameObject { set, name } => {
                let renamed = self
                    .document
                    .scene
                    .as_mut()
                    .is_some_and(|scene| scene.rename_object(set, &name));
                self.notices
                    .offer((!renamed).then(|| Message::error(Notice::ObjectSetNamesDifferDo)));
            }
            Command::ReorderObject { set, index } => {
                if let Some(scene) = self.document.scene.as_mut() {
                    scene.reorder_object(set, index);
                }
            }
            Command::DeleteObject { set, time, object } => {
                let spine = self.document.scene.as_ref().and_then(|scene| {
                    let target = scene.objects.get(set)?;
                    if target.kind() != grana_scene::ObjectKind::Spines {
                        return None;
                    }
                    let frame = target.frame_shared(time).ok().flatten()?;
                    let index = frame.index_of(object)?;
                    let anchor = frame.anchors().get(index).copied()?;
                    Some(grana_object::SpineEdit::remove(time, anchor))
                });
                if let Some(edit) = spine {
                    self.edit_spine(set, edit);
                } else {
                    let removed = self
                        .document
                        .scene
                        .as_mut()
                        .map(|scene| scene.delete_object(set, time, object));
                    match removed {
                        Some(Ok(true)) => {
                            self.defer_relations(set);
                            self.refresh_dependents(set);
                            self.resume_relations(set);
                        }
                        Some(Err(detail)) => self.notices.say(Message::error(Notice::context(
                            What::Applying,
                            self.object_name(set),
                            Notice::fault(detail),
                        ))),
                        Some(Ok(false)) | None => {}
                    }
                }
            }
            Command::DeleteFiltered => {
                self.delete_filtered();
            }
            Command::ExtractFiltered => {
                self.extract_filtered();
            }
            Command::DuplicateObject(set) => {
                let copied = match self.document.scene.as_mut() {
                    Some(scene) => scene.duplicate_object(set),
                    None => Ok(None),
                };
                match copied {
                    Ok(Some(copied)) => {
                        self.defer_relations(copied);
                        self.resume_relations(copied);
                    }
                    Ok(None) => {
                        self.notices.say(Message::error(Notice::ObjectSetBeCopied));
                    }
                    Err(detail) => {
                        self.notices.say(Message::error(Notice::fault(detail)));
                    }
                }
            }
            Command::MergeObjects { source, target } => {
                self.merge_objects(source, target);
            }
            Command::BooleanObjects {
                left,
                right,
                operator,
            } => {
                self.boolean_objects(left, right, operator);
            }
            Command::MergeSurfaces { set, time, objects } => {
                self.edit_surfaces(set, time, SurfaceEditRequest::Merge(objects));
            }
            Command::SplitSurface { set, time, object } => {
                self.edit_surfaces(set, time, SurfaceEditRequest::Split(object));
            }
            Command::EditFilament { set, edit } => {
                self.edit_filament(set, edit);
            }
            Command::DetectSpines(source) => {
                self.detect_spines(source);
            }
            Command::EditSpine { set, edit } => {
                self.edit_spine(set, edit);
            }
            Command::EditSpot { set, edit } => {
                self.edit_spot(set, edit);
            }
            Command::PaintMask {
                set,
                frame,
                anchor,
                tool,
                mode,
                radius,
                tolerance,
                points,
            } => {
                self.paint_mask(MaskPaint {
                    set,
                    frame,
                    anchor,
                    tool,
                    mode,
                    radius,
                    tolerance,
                    points,
                });
            }
            Command::ClearMask(set) => {
                self.clear_mask(set);
            }
            Command::RemoveObject(set) => {
                let masked = self.document.scene.as_ref().is_some_and(|scene| {
                    scene
                        .derived()
                        .iter()
                        .any(|entry| entry.spec().mask() == Some(set))
                });
                if masked {
                    self.notices
                        .say(Message::error(Notice::MaskChannelDerivesObjectSet));
                } else {
                    self.remove_object(set);
                }
            }
            Command::Detect(set) => self.detect_root(set),
            Command::CancelDetect(set) => {
                let set = self.detection_root(set).unwrap_or(set);
                if self
                    .analysis
                    .iter()
                    .any(|analysis| analysis.job() == Job::Import(set))
                {
                    self.remove_object(set);
                } else {
                    let kept = self.cancel(Job::Detect(set));
                    let kept = self.cancel(Job::Recut(set)) || kept;
                    if self.recut.is_some_and(|(pending, _)| pending == set) {
                        self.recut = None;
                    }
                    if kept {
                        self.notices
                            .say(Message::info(Notice::AnalysisStoppedObjectSetKept));
                    }
                }
            }
            Command::ClearObject(set) => {
                self.cancel(Job::Detect(set));
                self.cancel(Job::Import(set));
                self.cancel(Job::Recut(set));
                self.cancel(Job::Track(set));
                if self.recut.is_some_and(|(pending, _)| pending == set) {
                    self.recut = None;
                }
                self.clear_relations(set);
                if let Some(scene) = self.document.scene.as_mut() {
                    scene.clear_object(set);
                }
                self.refresh_dependents(set);
            }
            Command::AddSeed { set, position } => {
                if let Some(scene) = self.document.scene.as_mut() {
                    scene.add_seed(set, position);
                }
            }
            Command::RemoveSeed { set, index } => {
                if let Some(scene) = self.document.scene.as_mut() {
                    scene.remove_seed(set, index);
                }
            }
            Command::ClearSeeds(set) => {
                if let Some(scene) = self.document.scene.as_mut() {
                    scene.clear_seeds(set);
                }
            }
            Command::SetSeedSource { set, source } => {
                self.set_seed_source(set, source);
            }
            Command::AddRelation {
                source,
                target,
                shift,
            } => {
                self.add_relation(source, target, shift);
            }
            Command::MoveRelation {
                source,
                target,
                shift,
                next,
            } => self.move_relation(source, target, shift, next),
            Command::RemoveRelation {
                source,
                target,
                shift,
            } => self.remove_relation(source, target, shift),
            Command::Track(set) => self.start_tracks(set),
            Command::CancelTrack(set) => {
                self.cancel(Job::Track(set));
            }
            Command::ClearTracks(set) => {
                if let Some(scene) = self.document.scene.as_mut() {
                    scene.clear_tracks(set);
                }
            }
            Command::SelectChannel(index) => {
                if let Some(scene) = self.document.scene.as_mut() {
                    scene.select_channel(index);
                }
            }
            Command::SetChannelEnabled { channel, enabled } => {
                if let Some(scene) = self.document.scene.as_mut()
                    && let Some(target) = scene.channels.get_mut(channel)
                {
                    target.enabled = enabled;
                }
            }
            Command::SetChannelOpacity { channel, opacity } => {
                if let Some(scene) = self.document.scene.as_mut()
                    && let Some(target) = scene.channels.get_mut(channel)
                {
                    target.opacity = opacity.clamp(0.0, 1.0);
                }
            }
            Command::SetChannelTint { channel, tint } => {
                if let Some(scene) = self.document.scene.as_mut()
                    && channel < scene.channels.len()
                {
                    scene.set_channel_tint(channel, tint);
                }
            }
            Command::SetChannelProjection {
                channel,
                projection,
            } => {
                if let Some(scene) = self.document.scene.as_mut()
                    && channel < scene.channels.len()
                {
                    scene.set_channel_projection(channel, projection);
                }
            }
            Command::SetChannelGamma { channel, gamma } => {
                if !gamma.is_finite() {
                    grana_log::alert!(
                        "grana: the gamma {gamma} of channel {channel} is not a finite number and is ignored"
                    );
                } else if let Some(scene) = self.document.scene.as_mut()
                    && channel < scene.channels.len()
                {
                    scene.set_channel_gamma(
                        channel,
                        gamma.clamp(grana_volume::GAMMA_MINIMUM, grana_volume::GAMMA_MAXIMUM),
                    );
                }
            }
            Command::SetChannelEqualized { channel, equalized } => {
                if let Some(scene) = self.document.scene.as_mut()
                    && channel < scene.channels.len()
                    && !scene.set_channel_equalized(channel, equalized)
                {
                    grana_log::alert!(
                        "grana: channel {channel} cannot be equalized and the request is ignored"
                    );
                }
            }
            Command::PercentileWindow(channel) => {
                if let Some(scene) = self.document.scene.as_mut()
                    && channel < scene.channels.len()
                    && !scene.percentile_window(channel)
                {
                    grana_log::alert!(
                        "grana: channel {channel} holds no histogram for a percentile window and the request is ignored"
                    );
                }
            }
            Command::SetWindow { channel, window } => {
                if let Some(scene) = self.document.scene.as_mut() {
                    scene.set_window(channel, window.min(), window.max());
                }
            }
            Command::ResetWindow(channel) => {
                if let Some(scene) = self.document.scene.as_mut() {
                    scene.reset_window(channel);
                }
            }
            Command::SetTransfer { channel, transfer } => {
                if let Some(scene) = self.document.scene.as_mut()
                    && channel < scene.channels.len()
                {
                    assert!(
                        !scene.dataset.channels()[channel].indexed(),
                        "an indexed channel shows the palette of its source"
                    );
                    scene.channels[channel].set_transfer(transfer);
                }
            }
            Command::SetObjectVisible { set, visible } => {
                if let Some(target) = self.object_mut(set) {
                    target.set_visible(visible);
                }
            }
            Command::SetObjectLabels { set, labels } => {
                if let Some(target) = self.object_mut(set) {
                    target.set_labels(labels);
                }
            }
            Command::SetLabelMetric { set, metric } => {
                if let Some(scene) = self.document.scene.as_mut() {
                    scene.set_label_metric(set, metric);
                }
            }
            Command::AddManualLabel { set, name } => self.add_manual_label(set, name),
            Command::SetManualLabel {
                set,
                time,
                objects,
                label,
            } => self.set_manual_label(set, time, objects, label),
            Command::SetObjectHidden {
                set,
                time,
                objects,
                hidden,
            } => {
                if let Some(scene) = self.document.scene.as_mut()
                    && let Err(detail) = scene.set_object_hidden(set, time, &objects, hidden)
                {
                    self.notices.say(Message::error(Notice::fault(detail)));
                }
            }
            Command::ClearHidden(set) => {
                if let Some(scene) = self.document.scene.as_mut() {
                    scene.clear_hidden(set);
                }
            }
            Command::SetObjectColor { set, color } => {
                if let Some(target) = self.object_mut(set) {
                    target.set_color(color);
                }
            }
            Command::SetObjectOpacity { set, opacity } => {
                if let Some(target) = self.object_mut(set) {
                    target.set_opacity(opacity);
                }
            }
            Command::SetObjectMaterial { set, material } => {
                if let Some(scene) = self.document.scene.as_mut() {
                    scene.set_object_material(set, material);
                }
            }
            Command::SetObjectParams { set, params } => {
                let root = self.detection_root(set).unwrap_or(set);
                let imported = self
                    .document
                    .scene
                    .as_ref()
                    .and_then(|scene| scene.objects.get(root))
                    .is_some_and(|object| object.provenance().is_imported());
                if imported {
                    return effects;
                }
                let previous = self.object_mut(root).map(|target| {
                    let previous = target.params();
                    target.set_params(params);
                    previous
                });
                if let Some(previous) = previous {
                    self.recut(root, previous, params);
                }
            }
            Command::SetObjectColoring { set, coloring } => {
                if let Some(scene) = self.document.scene.as_mut() {
                    scene.set_object_coloring(set, coloring);
                }
            }
            Command::SetObjectMeshes { set, meshes } => {
                if let Some(scene) = self.document.scene.as_mut() {
                    scene.set_object_meshes(set, meshes);
                }
            }
            Command::SetObjectTrackExports { set, exports } => {
                if let Some(scene) = self.document.scene.as_mut() {
                    scene.set_object_track_exports(set, exports);
                }
            }
            Command::SetObjectSpatialData { set, spatialdata } => {
                if let Some(scene) = self.document.scene.as_mut() {
                    scene.set_object_spatialdata(set, spatialdata);
                }
            }
            Command::SetMask(source) => {
                if let Some(scene) = self.document.scene.as_mut() {
                    scene.set_mask(source);
                }
            }
            Command::SetMaskRadius(radius) => {
                if let Some(scene) = self.document.scene.as_mut() {
                    scene.set_mask_radius(radius);
                }
            }
            Command::SetMaskFilter(filter) => {
                if let Some(scene) = self.document.scene.as_mut() {
                    scene.set_mask_filter(filter);
                }
            }
            Command::AddPoint { at } => {
                let id = self.document.scene.as_mut().map(|scene| {
                    let frame = Some(scene.time());
                    let id = scene.annotations.add_point(at, frame);
                    scene.annotations.select(Some(id));
                    id
                });
                if let Some(id) = id {
                    self.sample_point(id);
                }
            }
            Command::AddDistance { from, to } => {
                if let Some(scene) = self.document.scene.as_mut() {
                    let frame = Some(scene.time());
                    let id = scene.annotations.add_distance(from, to, frame);
                    scene.annotations.select(Some(id));
                }
            }
            Command::AddAngle {
                vertex,
                first,
                second,
            } => {
                if let Some(scene) = self.document.scene.as_mut() {
                    let frame = Some(scene.time());
                    let id = scene.annotations.add_angle(vertex, first, second, frame);
                    scene.annotations.select(Some(id));
                }
            }
            Command::AddPolyline { points } => {
                if let Some(scene) = self.document.scene.as_mut() {
                    let frame = Some(scene.time());
                    let id = scene.annotations.add_polyline(points, frame);
                    scene.annotations.select(Some(id));
                }
            }
            Command::AddContour { points } => {
                if let Some(scene) = self.document.scene.as_mut() {
                    let frame = Some(scene.time());
                    let id = scene.annotations.add_contour(points, frame);
                    scene.annotations.select(Some(id));
                }
            }
            Command::AddText { at, text } => {
                if let Some(scene) = self.document.scene.as_mut() {
                    let frame = Some(scene.time());
                    let id = scene.annotations.add_text(at, &text, frame);
                    scene.annotations.select(Some(id));
                }
            }
            Command::RenameAnnotation { id, name } => {
                if let Some(scene) = self.document.scene.as_mut() {
                    scene.annotations.rename(id, &name);
                }
            }
            Command::SelectAnnotation(id) => {
                let frame = self.document.scene.as_mut().and_then(|scene| {
                    scene.annotations.select(id);
                    let id = id?;
                    scene.annotations.get(id)?.frame()
                });
                if let Some(frame) = frame {
                    self.set_time(frame);
                }
                if let Some(id) = id
                    && self.point_sample_stale(id)
                {
                    self.sample_point(id);
                }
            }
            Command::SetAnnotationVisible { id, visible } => {
                if let Some(scene) = self.document.scene.as_mut() {
                    scene.annotations.set_visible(id, visible);
                }
            }
            Command::SetAnnotationKind { id, kind } => {
                if let Some(scene) = self.document.scene.as_mut() {
                    scene.annotations.set_kind(id, kind);
                }
            }
            Command::SetAnnotationFrame { id, frame } => {
                if let Some(scene) = self.document.scene.as_mut() {
                    scene.annotations.set_frame(id, frame);
                }
            }
            Command::SampleProfile { id } => self.sample_profile(id),
            Command::SampleKymograph { id } => self.sample_kymograph(id),
            Command::SamplePoint { id } => self.sample_point(id),
            Command::RemoveAnnotation(id) => {
                if let Some(scene) = self.document.scene.as_mut() {
                    scene.annotations.remove(id);
                }
            }
            Command::ClearAnnotations => {
                if let Some(scene) = self.document.scene.as_mut() {
                    scene.annotations.clear();
                }
            }
            Command::CreateMorphProfile {
                set,
                frame,
                object,
                axis,
            } => {
                let created = match self.document.scene.as_mut() {
                    Some(scene) => scene.morph_profile(set, frame, object, axis),
                    None => Ok(None),
                };
                if let Err(detail) = created {
                    self.notices.say(Message::error(Notice::context(
                        What::Applying,
                        self.object_name(set),
                        Notice::fault(detail),
                    )));
                }
            }
            Command::SetMorphAxis { id, axis } => {
                let changed = match self.document.scene.as_mut() {
                    Some(scene) => scene.set_morph_axis(id, axis),
                    None => Ok(false),
                };
                if let Err(detail) = changed {
                    self.notices.say(Message::error(Notice::fault(detail)));
                }
            }
            Command::SetMorphStation { id, station } => {
                let changed = match self.document.scene.as_mut() {
                    Some(scene) => scene.set_morph_station(id, station),
                    None => Ok(false),
                };
                if let Err(detail) = changed {
                    self.notices.say(Message::error(Notice::fault(detail)));
                }
            }
            Command::RemoveMorphProfile { id } => {
                if let Some(scene) = self.document.scene.as_mut() {
                    scene.remove_morph_profile(id);
                }
            }
            Command::SetTrackParams { set, params } => {
                if let Some(target) = self.object_mut(set) {
                    target.set_track_params(params);
                }
            }
            Command::SetTrackVisible { set, visible } => {
                if let Some(target) = self.object_mut(set) {
                    target.set_track_visible(visible);
                }
            }
            Command::SetTrackThickness { set, thickness } => {
                if let Some(scene) = self.document.scene.as_mut() {
                    scene.set_track_thickness(set, thickness);
                }
            }
            Command::SetTrackColoring { set, coloring } => {
                if let Some(scene) = self.document.scene.as_mut() {
                    scene.set_track_coloring(set, coloring);
                }
            }
            Command::SelectTrack { set, track } => {
                if let Some(track) = track
                    && let Some(scene) = self.document.scene.as_mut()
                {
                    scene.select_track(set, track);
                }
            }
            Command::CutTrack { set, time, object } => {
                let cut = match self.document.scene.as_mut() {
                    Some(scene) => scene.cut_track(set, time, object),
                    None => Ok(false),
                };
                match cut {
                    Ok(true) => {}
                    Ok(false) => {
                        self.notices
                            .offer(Some(Message::error(Notice::TrackEndsAtFrameBe)));
                    }
                    Err(detail) => {
                        self.notices.say(Message::error(Notice::fault(detail)));
                    }
                }
            }
            Command::JoinTracks {
                set,
                source,
                target,
            } => {
                let joined = match self.document.scene.as_mut() {
                    Some(scene) => scene.join_tracks(set, source, target),
                    None => Ok(false),
                };
                match joined {
                    Ok(true) => {}
                    Ok(false) => {
                        self.notices
                            .offer(Some(Message::error(Notice::TrackJoinsLaterTrackThat)));
                    }
                    Err(detail) => {
                        self.notices.say(Message::error(Notice::fault(detail)));
                    }
                }
            }
            Command::DivideTracks {
                set,
                parent,
                first,
                second,
            } => {
                let divided = match self.document.scene.as_mut() {
                    Some(scene) => scene.divide_tracks(set, parent, first, second),
                    None => Ok(false),
                };
                match divided {
                    Ok(true) => {}
                    Ok(false) => {
                        self.notices
                            .offer(Some(Message::error(Notice::DivisionLinksTrackEndTwo)));
                    }
                    Err(detail) => {
                        self.notices.say(Message::error(Notice::fault(detail)));
                    }
                }
            }
            Command::MergeTracks {
                set,
                first,
                second,
                child,
            } => {
                let merged = match self.document.scene.as_mut() {
                    Some(scene) => scene.merge_tracks(set, first, second, child),
                    None => Ok(false),
                };
                match merged {
                    Ok(true) => {}
                    Ok(false) => {
                        self.notices
                            .offer(Some(Message::error(Notice::MergeJoinsTwoEarlierTrack)));
                    }
                    Err(detail) => {
                        self.notices.say(Message::error(Notice::fault(detail)));
                    }
                }
            }
            Command::ReparentTrack { set, child, parent } => {
                let adopted = match self.document.scene.as_mut() {
                    Some(scene) => scene.reparent_track(set, child, parent),
                    None => Ok(false),
                };
                match adopted {
                    Ok(true) => {}
                    Ok(false) => {
                        self.notices
                            .offer(Some(Message::error(Notice::ParentTrackEndsDaughterStarts)));
                    }
                    Err(detail) => {
                        self.notices.say(Message::error(Notice::fault(detail)));
                    }
                }
            }
            Command::DetachTrack { set, child } => {
                let detached = match self.document.scene.as_mut() {
                    Some(scene) => scene.detach_track(set, child),
                    None => Ok(false),
                };
                match detached {
                    Ok(true) => {}
                    Ok(false) => {
                        self.notices
                            .offer(Some(Message::error(Notice::TrackStartsLineageParent)));
                    }
                    Err(detail) => {
                        self.notices.say(Message::error(Notice::fault(detail)));
                    }
                }
            }
            Command::SetRegion(region) => {
                if let Some(scene) = self.document.scene.as_mut() {
                    scene.set_region(region);
                }
            }
            Command::SetClip(clip) => {
                if let Some(scene) = self.document.scene.as_mut() {
                    scene.set_clip(clip);
                }
            }
            Command::SetCalibration {
                spacing,
                frame_interval,
                retention,
            } => {
                if !self.analysis.is_empty() || self.writing() {
                    self.notices
                        .say(Message::error(Notice::WaitRunningAnalysisOrExport));
                    return Effects::default();
                }
                if !(frame_interval.is_finite() && frame_interval > 0.0) {
                    self.notices.say(Message::error(Notice::context(
                        What::Calibrating,
                        self.dataset_name(),
                        Notice::fault(grana_i18n::Fault::FrameInterval),
                    )));
                    return Effects::default();
                }
                let Some(scene) = self.document.scene.as_mut() else {
                    self.notices.say(Message::error(Notice::NoDataset));
                    return Effects::default();
                };
                let spatial = match scene.recalibrate(spacing, retention) {
                    Ok(changed) => changed,
                    Err(detail) => {
                        self.notices.say(Message::error(Notice::context(
                            What::Calibrating,
                            self.dataset_name(),
                            Notice::fault(detail),
                        )));
                        return Effects {
                            repaint: true,
                            ..Effects::default()
                        };
                    }
                };
                let temporal = scene
                    .retime(frame_interval)
                    .expect("the validated frame interval is a positive finite duration");
                if !spatial && !temporal {
                    self.notices.say(Message::info(Notice::VoxelSize(
                        spacing.x(),
                        spacing.y(),
                        spacing.z(),
                    )));
                    return Effects::default();
                }
                if spatial {
                    self.document.measure.reset();
                    self.install_channels();
                    self.reload_streamed();
                    self.replace();
                    if let Some(scene) = self.document.scene.as_ref() {
                        self.document.mask_stamps = scene.mask_stamps();
                        match scene.mask_extents(scene.time()) {
                            Ok(extents) => self.mask_extents = extents,
                            Err(fault) => self.notices.say(Message::error(Notice::fault(fault))),
                        }
                    }
                    let remeasured = self.remeasure_relations();
                    self.notices.say(Message::info(match remeasured {
                        0 => Notice::VoxelSize(spacing.x(), spacing.y(), spacing.z()),
                        count => Notice::VoxelSizeRemeasured(
                            spacing.x(),
                            spacing.y(),
                            spacing.z(),
                            count,
                        ),
                    }));
                } else {
                    self.document.measure.retime();
                    self.update_analysis_channels();
                }
                if temporal {
                    self.notices
                        .say(Message::info(Notice::FrameInterval(frame_interval)));
                }
            }
            Command::SetExposure(exposure) => {
                if let Some(scene) = self.document.scene.as_mut() {
                    scene.exposure = exposure;
                }
            }
            Command::SetShading(shading) => {
                if let Some(scene) = self.document.scene.as_mut() {
                    scene.shading = shading;
                }
            }
            Command::ResetRendering => {
                if let Some(scene) = self.document.scene.as_mut() {
                    scene.shading = Shading::default();
                    scene.exposure = 1.0;
                }
            }
            Command::SetMeasureSet(set) => match (set, self.document.scene.as_mut()) {
                (Some(set), Some(scene)) => self.document.measure.select(set, scene),
                (Some(_), None) => {}
                (None, _) => self.document.measure.clear(),
            },
            Command::SetMeasureTarget(target) => {
                if let Some(scene) = self.document.scene.as_ref() {
                    self.document.measure.set_target(target, scene);
                }
            }
            Command::SetMeasurePlugin(plugin) => {
                self.document.measure.set_plugin(plugin);
            }
            Command::TrainClassifier { set, features } => self.train_classifier(set, features),
            Command::TrainLabelledClassifier { set, features } => {
                self.train_labelled_classifier(set, features);
            }
            Command::CorrectClassifierObjects {
                set,
                objects,
                class,
            } => self.correct_classifier_objects(set, objects, class),
            Command::RefineClassifier { set } => self.refine_classifier(set),
            Command::SampleUncertainObjects { set } => self.sample_uncertain_objects(set),
            Command::ExportClassifierPreset { set } => self.export_classifier_preset(set),
            Command::ImportClassifierPreset { set } => self.import_classifier_preset(set),
            Command::ClearClassifier(set) => {
                if let Some(scene) = self.document.scene.as_mut() {
                    scene.clear_classifier(set);
                }
            }
            Command::SetGrouping { set, grouping } => {
                if let Some(scene) = self.document.scene.as_mut() {
                    scene.set_grouping(set, grouping);
                }
            }
            Command::AddFormulaColumn {
                set,
                label,
                key,
                expression,
            } => self.add_formula_column(set, label, key, expression),
            Command::RemoveFormulaColumn { set, index } => {
                self.remove_formula_column(set, index);
            }
            Command::SetMeasureGroup(group) => {
                if let Some(scene) = self.document.scene.as_mut() {
                    self.document.measure.set_group(group, scene);
                }
                if group != grana_measure::Group::Object {
                    self.document.measure.set_plugin(None);
                }
            }
            Command::SetMeasureAggregate(aggregate) => {
                if let Some(scene) = self.document.scene.as_mut() {
                    self.document.measure.set_aggregate(aggregate, scene);
                }
            }
            Command::SetMeasureScope(scope) => self.document.measure.set_scope(scope),
            Command::SetLasso(lasso) => self.document.measure.set_lasso(lasso),
            Command::AddFilter => self.document.measure.add_filter(),
            Command::RemoveFilter(index) => self.document.measure.remove_filter(index),
            Command::SetFilter { index, filter } => self.document.measure.set_filter(index, filter),
            Command::RetargetFilter { index, column } => {
                self.document.measure.retarget_filter(index, column);
            }
            Command::SetColumnVisible { index, visible } => {
                self.document.measure.set_column_visible(index, visible);
            }
            Command::ShowAllColumns => self.document.measure.show_all_columns(),
            Command::SetMeasureVisibility(visible) => self.document.measure.set_visibility(visible),
            Command::SetMeasureView(view) => self.document.measure.set_view(view),
            Command::SetPlotAxis { axis, column } => self.document.measure.set_axis(axis, column),
            Command::SetGate {
                column,
                minimum,
                maximum,
            } => self.document.measure.set_gate(column, minimum, maximum),
            Command::SetCategoryGate { column, categories } => {
                self.document.measure.set_category_gate(column, categories);
            }
            Command::ToggleSort(index) => self.document.measure.toggle_sort(index),
            Command::SetColocPair(pair) => {
                if let Some(scene) = self.document.scene.as_mut() {
                    scene.coloc.set_pair(pair, scene.channels.len());
                }
            }
            Command::SetColocThresholds(thresholds) => {
                if let Some(scene) = self.document.scene.as_mut() {
                    scene.coloc.set_thresholds(thresholds);
                }
            }
            Command::SetColocSettings(settings) => {
                if let Some(scene) = self.document.scene.as_mut() {
                    scene.coloc.set_settings(settings);
                }
            }
            Command::RemoveColocResult(pair) => {
                if let Some(scene) = self.document.scene.as_mut() {
                    scene.coloc.remove_result(pair);
                }
            }
            Command::ComputeColoc => self.start_coloc(),
            Command::CancelColoc => {
                self.cancel(Job::Coloc);
            }
            Command::ComputeObjectColoc(set) => self.start_object_coloc(set),
            Command::CancelObjectColoc(set) => {
                self.cancel(Job::ObjectColoc(set));
            }
            Command::ClearObjectColoc(set) => {
                if let Some(scene) = self.document.scene.as_mut() {
                    scene.clear_object_coloc(set);
                }
            }
            Command::ComputeDistanceProfile(set) => self.start_distance_profile(set),
            Command::CancelDistanceProfile(set) => {
                self.cancel(Job::DistanceProfile(set));
            }
            Command::ClearDistanceProfile(set) => {
                if let Some(scene) = self.document.scene.as_mut() {
                    scene.clear_distance_profile(set);
                }
            }
            Command::ExportDistanceProfileCsv(set) => self.export_distance_profile_csv(set),
            Command::ExportDistanceProfileSvg(set) => effects.distance_profile = Some(set),
            Command::ExportMorphProfileCsv(id) => self.export_morph_profile_csv(id),
            Command::ExportMorphProfileSvg(id) => effects.morph_profile = Some(id),
            Command::AnalyzeLocalizations(set) => self.start_localizations(set),
            Command::SetLocalizationSpec { set, spec } => {
                if let Some(scene) = self.document.scene.as_mut() {
                    scene.set_localization_spec(set, spec);
                }
            }
            Command::SetLocalizationGroupColored { set, group_colored } => {
                if let Some(scene) = self.document.scene.as_mut() {
                    scene.set_localization_group_colored(set, group_colored);
                }
            }
            Command::SetLocalizationProjected { set, projected } => {
                if let Some(scene) = self.document.scene.as_mut() {
                    scene.set_localization_projected(set, projected);
                }
            }
            Command::SetLocalizationClusters { set, clusters } => {
                if let Some(scene) = self.document.scene.as_mut() {
                    scene.set_localization_clusters(set, clusters);
                }
            }
            Command::SetLocalizationLayer { set, layer } => {
                if let Err(detail) = self.localization.set_layer(set, layer) {
                    self.notices.say(Message::error(Notice::context(
                        What::Applying,
                        self.object_name(set),
                        Notice::fault(detail),
                    )));
                }
            }
            Command::ClusterLocalizations(set) => self.start_clusters(set),
            Command::EstimateLocalizationClusters(set) => self.estimate_clusters(set),
            Command::CancelClusters(set) => {
                self.cancel(Job::Clusters(set));
            }
            Command::CancelLocalizations(set) => self.cancel_localizations(set),
            Command::ClearLocalizations(set) => self.clear_localizations(set),
            Command::ExportLocalizationImage(set) => self.export_localization_image(set),
            Command::ExportLocalizationComposite => self.export_localization_composite(),
            Command::ComputeDrift => self.start_drift(),
            Command::ComputeLocalizationDrift(set) => self.start_localization_drift(set),
            Command::CancelDrift => {
                self.cancel(Job::Drift);
            }
            Command::ClearDrift => self.clear_drift(),
            Command::SetDriftReference(reference) => self.set_drift_reference(reference),
            Command::SetDriftOffset { time, offset } => self.set_drift_offset(time, offset),
            Command::RegisterChannels(reference) => self.start_registration(reference),
            Command::RegisterFromLocalizations(reference) => {
                self.start_fiducial_registration(reference)
            }
            Command::CancelRegistration => {
                self.cancel(Job::Register);
            }
            Command::ClearRegistration => self.clear_registration(),
            Command::ExportColoc => self.export_coloc(),
            Command::ExportMeasure => self.export_measure(),
            Command::ExportSholl(set) => self.export_sholl(set),
            Command::ExportPoints => self.export_points(),
            Command::ExportProvenance => self.export_provenance(),
            Command::ExportPackage => self.export_package(),
            Command::ExportRelation {
                source,
                target,
                shift,
            } => self.export_relation(source, target, shift),
            Command::ExportMeshes { scope, format } => self.export_meshes(scope, format),
            Command::ExportLabels(set) => self.export_labels(set),
            Command::ExportLabelArchive(set) => self.export_label_archive(set),
            Command::ExportAllLabels => self.export_all_labels(),
            Command::ExportDataset => self.export_dataset(),
            Command::ExportSpatialData => self.export_spatialdata(),
            Command::ExportPlate => self.export_plate(),
            Command::ExportGeff(set) => self.choose_export_geff(set),
            Command::ExportTrackMate(set) => self.choose_export_trackmate(set),
            Command::ExportCtc(set) => self.choose_export_ctc(set),
            Command::ExportLocalizations(set) => self.choose_export_localizations(set),
            Command::CaptureProtocol => self.capture_protocol(),
            Command::ApplyProtocol => self.apply_protocol(),
            Command::LoadProtocol => self.load_protocol(),
            Command::SaveProtocol => self.save_protocol(),
            Command::SetWorkflowStep { step, enabled } => {
                self.set_workflow_step(&step, enabled);
            }
            Command::SetWorkflowParameter {
                step,
                parameter,
                value,
            } => self.set_workflow_parameter(&step, &parameter, value),
            Command::AddBatchDatasets => self.add_batch_datasets(),
            Command::AddBatchRemote(url) => self.add_batch_remote(url),
            Command::ClearBatchDatasets => {
                self.batch_datasets.clear();
                self.batch_rows.clear();
                self.batch_review = None;
                self.batch_review_pending = None;
                self.batch_sweep.clear();
            }
            Command::ChooseBatchOutput => self.choose_batch_output(),
            Command::OpenBatchRun => self.open_batch_run(),
            Command::ReviewBatchDataset(index) => self.review_batch_dataset(index),
            Command::RecordBatchCorrection => self.record_batch_correction(),
            Command::ClearBatchCorrection => self.clear_batch_correction(),
            Command::SetBatchJobs(jobs) => self.set_batch_jobs(jobs),
            Command::SweepBatchDataset {
                dataset,
                set,
                parameter,
                value,
            } => self.sweep_batch_dataset(dataset, &set, &parameter, value),
            Command::ClearBatchSweep(dataset) => self.clear_batch_sweep(dataset),
            Command::SetBatchProject(project) => {
                self.batch_project = project;
                self.reset_batch_rows();
            }
            Command::SetBatchChannels(channels) => {
                self.batch_channels = channels;
                self.reset_batch_rows();
            }
            Command::SetBatchMovies(movies) => self.set_batch_movies(movies),
            Command::SetBatchSequences(sequences) => self.set_batch_sequences(sequences),
            Command::SetStitchGrid { rows, columns } => {
                self.set_stitch_grid(rows, columns);
            }
            Command::SetStitchChannel(channel) => {
                self.set_stitch_channel(channel);
            }
            Command::SetStitchSeries(series) => {
                self.set_stitch_series(series);
            }
            Command::ConfirmStitch => {
                self.confirm_stitch();
            }
            Command::CancelStitch => {
                self.cancel_stitch();
            }
            Command::RunBatch => self.run_batch(),
            Command::PauseBatch => self.set_batch_paused(true),
            Command::ResumeBatch => self.set_batch_paused(false),
            Command::CancelBatch => {
                if let Some(batch) = &self.batch {
                    batch.control().cancel();
                }
                self.batch_paused = false;
            }
            Command::SetKeyframe => effects.keyframe = true,
            Command::SaveView => {
                self.save_view();
            }
            Command::ApplyView(index) => {
                self.apply_view(index);
            }
            Command::RemoveView(index) => {
                self.remove_view(index);
            }
            Command::ClearKeyframes => self.document.animations.current_mut().clear(),
            Command::DeleteKeyframe(index) => {
                self.document.animations.current_mut().remove(index);
            }
            Command::SetTimelineFps(fps) => self.document.animations.current_mut().set_fps(fps),
            Command::SetTimelineDuration(duration) => {
                self.document
                    .animations
                    .current_mut()
                    .set_duration(duration);
            }
            Command::SaveAnimation { name } => {
                self.save_animation(&name);
            }
            Command::SelectAnimation(index) => {
                self.select_animation(index);
            }
            Command::RemoveAnimation(index) => {
                self.remove_animation(index);
            }
            Command::ExportMovie { transparent } => effects.movie = Some(transparent),
            Command::SetExport(export) => self.document.export = export,
            Command::ExportSequence => effects.sequence = true,
            Command::CancelExport => effects.cancel_export = true,
            Command::Undo | Command::Redo => {
                unreachable!("undo and redo run before the document commands")
            }
        }
        if let Some(recording) = recording {
            self.commit_edit(recording);
        }
        self.touch();
        effects
    }

    pub(super) fn begin_edit(&self, command: &Command) -> Option<Recording> {
        self.begin_change(command.edit()?)
    }

    pub(super) fn begin_change(&self, edit: Edit) -> Option<Recording> {
        if self.loading.is_some() {
            return None;
        }
        let undo = if self.document.history.coalesces(&edit) {
            Undo::Coalesced
        } else {
            Undo::Snapshot(Box::new(self.snapshot()?))
        };
        Some(Recording {
            edit,
            undo,
            hash: self.edit_hash()?,
            analyses: self.analysis.len(),
        })
    }

    pub(super) fn commit_edit(&mut self, recording: Recording) {
        let Recording {
            edit,
            undo,
            hash,
            analyses,
        } = recording;
        let changed = self.edit_hash() != Some(hash);
        let started = self.analysis.len() > analyses;
        if changed || (edit.asynchronous() && started) {
            self.deferred = false;
            self.document.history.record(edit, undo);
        }
    }

    pub(super) fn snapshot(&self) -> Option<Snapshot> {
        let scene = self.document.scene.as_ref()?;
        Some(Snapshot::capture(
            scene,
            &self.document.measure,
            &self.document.animations,
            self.document.export,
            &self.document.views,
            &self.document.figure,
            self.document.current_view.as_ref().map(|view| view.camera),
        ))
    }

    pub(super) fn undo(&mut self) -> Effects {
        if self.loading.is_some() {
            return Effects::default();
        }
        let Some(current) = self.snapshot() else {
            return Effects::default();
        };
        let Some((edit, snapshot)) = self.document.history.undo(current) else {
            return Effects::default();
        };
        self.edits.clear();
        self.abandon(edit);
        self.restore(snapshot);
        self.touch();
        Effects {
            repaint: true,
            ..Effects::default()
        }
    }

    pub(super) fn redo(&mut self) -> Effects {
        if self.loading.is_some() {
            return Effects::default();
        }
        let Some(current) = self.snapshot() else {
            return Effects::default();
        };
        let Some((edit, snapshot)) = self.document.history.redo(current) else {
            return Effects::default();
        };
        self.edits.clear();
        self.abandon(edit);
        self.restore(snapshot);
        self.touch();
        Effects {
            repaint: true,
            ..Effects::default()
        }
    }

    pub(super) fn abandon(&mut self, edit: Edit) {
        if let Some(set) = ObjectSetId::from_raw(edit.target()) {
            match edit.action() {
                Action::Detect => {
                    let mut targets = vec![set];
                    if let Some(root) = self.detection_root(set)
                        && root != set
                    {
                        targets.push(root);
                    }
                    for target in targets {
                        self.cancel(Job::Detect(target));
                        self.cancel(Job::Track(target));
                        self.cancel(Job::Recut(target));
                        if self.recut.is_some_and(|(pending, _)| pending == target) {
                            self.recut = None;
                        }
                    }
                }
                Action::ObjectParameters => {
                    let root = self.detection_root(set).unwrap_or(set);
                    for target in [set, root] {
                        self.cancel(Job::Recut(target));
                        if self.recut.is_some_and(|(pending, _)| pending == target) {
                            self.recut = None;
                        }
                    }
                }
                Action::Track => {
                    self.cancel(Job::Track(set));
                }
                Action::Cluster => {
                    self.cancel(Job::Clusters(set));
                }
                Action::ObjectColoc => {
                    self.cancel(Job::ObjectColoc(set));
                }
                Action::DistanceProfile => {
                    self.cancel(Job::DistanceProfile(set));
                }
                Action::Relation => {
                    self.analysis.retain(|analysis| {
                            !matches!(analysis.job(), Job::Relation { target, .. } if target == set)
                        });
                    self.progress.retain(|progress| {
                            !matches!(progress.job, Job::Relation { target, .. } if target == set)
                        });
                }
                _ => {}
            }
        }
        if edit.action() == Action::ComputeColoc {
            self.cancel(Job::Coloc);
        }
    }

    pub(super) fn restore(&mut self, snapshot: Snapshot) {
        let Snapshot {
            scene: state,
            measure,
            animations,
            export,
            views,
            figure,
            camera,
            pyramid,
        } = snapshot;
        let Some(scene) = self.document.scene.as_mut() else {
            return;
        };
        let recalibrated = scene.dataset.pyramid() != &pyramid;
        scene.dataset = scene.dataset.with_pyramid(pyramid);
        let derived = scene.derived_shared();
        if let Err(fault) = scene.restore(state) {
            grana_log::error!(
                target: "grana::history",
                detail = fault.detail(),
                "the recorded state does not fit the scene"
            );
            self.notices
                .say(Message::error(Notice::RecordedStateLongerFitsScene));
            return;
        }
        let derived = scene.derived_shared() != derived;
        self.document.measure.restore(measure, scene);
        self.document.measure.set_roi(scene.region_scope());
        self.document.animations = animations.clamped(scene.frame_count());
        self.document.export = export;
        self.document.views = views;
        self.document.figure = figure;
        let placed = camera.filter(|camera| {
            self.document
                .current_view
                .as_ref()
                .is_none_or(|view| view.camera != *camera)
        });
        if let Some(camera) = placed {
            self.document.view = Some(ViewState {
                camera,
                timeline: self.document.animations.current().clone(),
                export: self.document.export,
            });
        }
        if let Some(source) = &self.source {
            source.set_time(scene.time());
        }
        let existing = scene.objects.iter().map(|set| set.id()).collect::<Vec<_>>();
        let reel = grana_volume::Reel::new(scene.frame_count(), scene.time());
        self.feed.retain_live(|request| reel.live(request.time));
        self.realign();
        if recalibrated {
            self.install_channels();
            self.reload_streamed();
            if let Some(scene) = self.document.scene.as_ref() {
                self.document.mask_stamps = scene.mask_stamps();
                match scene.mask_extents(scene.time()) {
                    Ok(extents) => self.mask_extents = extents,
                    Err(fault) => self.notices.say(Message::error(Notice::fault(fault))),
                }
            }
        }
        if derived {
            self.relayout_channels();
        }
        let stale = self
            .analysis
            .iter()
            .map(|analysis| analysis.job())
            .filter(|job| !job.present(|set| existing.contains(&set)))
            .collect::<Vec<_>>();
        for job in stale {
            self.halt(job);
        }
        self.resume
            .retain(|(source, target, _)| existing.contains(source) && existing.contains(target));
        if self
            .recut
            .is_some_and(|(pending, _)| !existing.contains(&pending))
        {
            self.recut = None;
        }
    }

    pub(super) fn object_mut(&mut self, set: ObjectSetId) -> Option<&mut grana_scene::ObjectSet> {
        self.document.scene.as_mut()?.objects.get_mut(set)
    }
}
