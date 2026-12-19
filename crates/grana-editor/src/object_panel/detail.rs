use super::*;

pub(super) fn origin<'a>(
    ctx: &mut BuildContext<'_, Message>,
    state: &'a View<'a>,
    id: ObjectSetId,
) -> Option<Element<'a, Message>> {
    let set = state.scene.objects.get(id)?;
    let language = ctx.language();
    let name = |id: ObjectSetId| {
        state.scene.objects.get(id).map_or_else(
            || grana_i18n::object::object_set(language).to_string(),
            |set| set.name().to_string(),
        )
    };
    let text = match set.provenance() {
        Provenance::Detection | Provenance::Traced { .. } => return None,
        Provenance::Segmented { .. } => grana_i18n::object::segments(language).to_string(),
        Provenance::Imported { label } => grana_i18n::object::imported_from(language, label),
        Provenance::Interop { file, .. } => grana_i18n::object::imported_from(language, file),
        Provenance::Localized { .. } => {
            grana_i18n::object::detected_localizations(language).to_string()
        }
        Provenance::Attached { file, .. } => grana_i18n::object::attached_from(language, file),
        Provenance::Filtered { source, .. } => {
            grana_i18n::object::filtered_from(language, &name(*source))
        }
        Provenance::Copied { source } => grana_i18n::object::copy_of(language, &name(*source)),
        Provenance::Edited { source, edits } => {
            grana_i18n::object::edited_from(language, &name(*source), edits.len())
        }
        Provenance::FilamentEdited { source, edits } => {
            grana_i18n::object::edited_from(language, &name(*source), edits.len())
        }
        Provenance::Spines { source, edits } => {
            grana_i18n::object::spined_from(language, &name(*source), edits.len())
        }
        Provenance::SpotEdited { source, edits } => {
            grana_i18n::object::spotted_from(language, &name(*source), edits.len())
        }
        Provenance::Masked { source, strokes } => {
            grana_i18n::object::painted_from(language, &name(*source), strokes.len())
        }
        Provenance::Transformed { source, pinned, .. } => {
            grana_i18n::object::transformed_by(language, pinned.name(), &name(*source))
        }
        Provenance::Merged { parts } => grana_i18n::object::merged_from(
            language,
            &parts
                .iter()
                .map(|part| part.name())
                .collect::<Vec<_>>()
                .join(" + "),
        ),
        Provenance::Boolean {
            operator,
            right: other,
            ..
        } => {
            let operator = match operator {
                grana_scene::SetOperator::Intersect => {
                    grana_i18n::object::boolean_intersect(language)
                }
                grana_scene::SetOperator::Difference => {
                    grana_i18n::object::boolean_difference(language)
                }
                grana_scene::SetOperator::Union => grana_i18n::object::boolean_union(language),
            };
            grana_i18n::object::combined_from(language, operator, &name(*other))
        }
    };
    Some(view::labelled(
        ctx,
        grana_i18n::object::origin(language),
        &text,
    ))
}

pub(super) fn attached<'a>(
    ctx: &mut BuildContext<'_, Message>,
    state: &'a View<'a>,
    id: ObjectSetId,
) -> Option<Element<'a, Message>> {
    let set = state.scene.objects.get(id)?;
    let intensities = set.provenance().intensities()?;
    let language = ctx.language();
    let frames = (0..state.scene.frame_count())
        .filter(|time| set.frame_stamp(*time).is_some())
        .count();
    let objects = (0..state.scene.frame_count())
        .map(|time| set.object_count(time))
        .sum::<usize>();
    let text = match intensities {
        IntensitySource::Statistics => {
            grana_i18n::object::import_statistics(language, frames, objects)
        }
        IntensitySource::Sampled => grana_i18n::object::import_sampled(language, frames, objects),
    };
    Some(view::labelled(
        ctx,
        grana_i18n::object::import(language),
        &text,
    ))
}

pub(super) fn curated<'a>(
    ctx: &mut BuildContext<'_, Message>,
    state: &'a View<'a>,
    id: ObjectSetId,
) -> Option<Element<'a, Message>> {
    let set = state.scene.objects.get(id)?;
    let curation = set.curation();
    if curation.is_empty() {
        return None;
    }
    let language = ctx.language();
    let mut parts = Vec::new();
    let removed = curation.removal_count();
    if removed > 0 {
        parts.push(grana_i18n::object::removed(language, removed));
    }
    let edits = curation.edit_count();
    if edits == 1 {
        parts.push(grana_i18n::object::track_edit(language, edits));
    } else if edits > 0 {
        parts.push(grana_i18n::object::track_edits(language, edits));
    }
    if parts.is_empty() {
        return None;
    }
    Some(view::labelled(
        ctx,
        grana_i18n::object::curated(language),
        &parts.join(" · "),
    ))
}

pub(super) fn params<'a>(
    ctx: &mut BuildContext<'_, Message>,
    state: &'a View<'a>,
    id: ObjectSetId,
) -> Vec<Element<'a, Message>> {
    let Some(set) = state.scene.objects.get(id) else {
        return Vec::new();
    };
    let kind = set.kind();
    let space = state.scene.space();
    let spacing = state.scene.dataset.spacing();
    let world = state.scene.dataset.world_size().max_element();
    let params = set.params();
    let language = ctx.language();
    let mut children = Vec::new();
    if let Some(segment) = set.provenance().segment() {
        for (index, field) in SEGMENT_FIELDS.iter().enumerate() {
            let (minimum, maximum) = bounds(field, spacing, world);
            let Some(value) = segment.field(index) else {
                continue;
            };
            let value = value.clamp(minimum, maximum);
            let readout = format!("{value:.3}{}", field.unit.suffix(space));
            let label = capitalized(&grana_i18n::object::parameter(language, field.label));
            let segment = segment.clone();
            children.push(crate::view::slider_readout(
                ctx,
                &format!("object.{}.segment.{index}", id.raw()),
                Some(&label),
                value,
                (minimum..=maximum, field.logarithmic),
                &readout,
                move |value: f32| {
                    let mut next = segment.clone();
                    next.set_field(index, value.clamp(minimum, maximum));
                    Command::SetSegment {
                        set: id,
                        params: next,
                    }
                },
            ));
        }
        return children;
    }
    let range = state.scene.dataset.channels()[set.channel()].intensity();
    if matches!(kind, ObjectKind::Surfaces | ObjectKind::Filaments)
        && let Some(threshold) = params.threshold()
    {
        let options = [
            grana_i18n::object::threshold_local(language),
            grana_i18n::object::threshold_absolute(language),
        ];
        let held = threshold;
        let mode = crate::view::segmented(
            ctx,
            &format!("object.{}.threshold-mode", id.raw()),
            &[options[0], options[1]],
            usize::from(held.is_absolute()),
            move |mode: usize| {
                let mut next = params;
                next.set_threshold(match (mode, held) {
                    (1, grana_object::Threshold::Absolute(value)) => {
                        grana_object::Threshold::Absolute(value)
                    }
                    (0, grana_object::Threshold::Local(value)) => {
                        grana_object::Threshold::Local(value)
                    }
                    (1, _) => grana_object::Threshold::absolute(range.value(held.value())),
                    _ => grana_object::Threshold::local(range.unit(held.value())),
                });
                Message::Command(Command::SetObjectParams {
                    set: id,
                    params: next,
                })
            },
        );
        let automatic = state.scene.dataset.channels()[set.channel()]
            .histogram()
            .and_then(grana_volume::Histogram::otsu);
        let mut controls = vec![mode];
        if let Some(value) = automatic {
            let mut next = params;
            next.set_threshold(grana_object::Threshold::absolute(value));
            controls.push(
                view::button_with(
                    ctx,
                    grana_i18n::inspector::auto(language),
                    Role::SurfaceHigh,
                    Length::Fill,
                )
                .named(&format!("object.{}.threshold-auto", id.raw()))
                .press(Message::Command(Command::SetObjectParams {
                    set: id,
                    params: next,
                })),
            );
        }
        children.push(grana_ui::column().gap(6.0).children(controls));
    }
    let fields = kind.fields();
    let mut index = 0;
    while index < fields.len() {
        if lateral_pair(fields, index) {
            let (x, y) = match (params.value(index), params.value(index + 1)) {
                (Some(x), Some(y)) => (x, y),
                _ => {
                    index += 2;
                    continue;
                }
            };
            if spacing.x() == spacing.y() && x == y {
                let field = fields[index];
                let (minimum, maximum) = pair_bounds(&field, spacing, world);
                let value = x.clamp(minimum, maximum);
                let applied = limited(kind, params, spacing, index, 0);
                let readout = readout_text(language, x, value, applied, field.unit, space);
                let label = capitalized(&grana_i18n::object::parameter(language, field.label));
                children.push(crate::view::slider_readout(
                    ctx,
                    &format!("object.{}.param.{index}", id.raw()),
                    Some(&label),
                    value,
                    (minimum..=maximum, field.logarithmic),
                    &readout,
                    move |value: f32| {
                        let value = value.clamp(minimum, maximum);
                        let mut next = params;
                        next.set_value(index, value);
                        next.set_value(index + 1, value);
                        Command::SetObjectParams {
                            set: id,
                            params: next,
                        }
                    },
                ));
            } else {
                for (offset, field) in fields[index..index + 2].iter().enumerate() {
                    let slot = index + offset;
                    let field = *field;
                    let axis = axis_index(field.axis);
                    let (minimum, maximum) = bounds(&field, spacing, world);
                    let Some(requested) = params.value(slot) else {
                        continue;
                    };
                    let value = requested.clamp(minimum, maximum);
                    let applied = limited(kind, params, spacing, slot, axis);
                    let readout =
                        readout_text(language, requested, value, applied, field.unit, space);
                    let label = capitalized(&grana_i18n::object::parameter_axis(
                        language,
                        field.label,
                        axis,
                    ));
                    children.push(crate::view::slider_readout(
                        ctx,
                        &format!("object.{}.param.{slot}", id.raw()),
                        Some(&label),
                        value,
                        (minimum..=maximum, field.logarithmic),
                        &readout,
                        move |value: f32| {
                            let mut next = params;
                            next.set_value(slot, value.clamp(minimum, maximum));
                            Command::SetObjectParams {
                                set: id,
                                params: next,
                            }
                        },
                    ));
                }
            }
            index += 2;
        } else {
            let field = fields[index];
            let (minimum, maximum) = if index == 0
                && params
                    .threshold()
                    .is_some_and(|threshold| threshold.is_absolute())
            {
                (range.min(), range.max())
            } else {
                bounds(&field, spacing, world)
            };
            let Some(requested) = params.value(index) else {
                continue;
            };
            let value = requested.clamp(minimum, maximum);
            let applied = limited(kind, params, spacing, index, axis_index(field.axis));
            let readout = readout_text(language, requested, value, applied, field.unit, space);
            let label = match field.axis {
                ParamAxis::X | ParamAxis::Y | ParamAxis::Z => {
                    capitalized(&grana_i18n::object::parameter_axis(
                        language,
                        field.label,
                        axis_index(field.axis),
                    ))
                }
                ParamAxis::Scalar => {
                    capitalized(&grana_i18n::object::parameter(language, field.label))
                }
            };
            children.push(crate::view::slider_readout(
                ctx,
                &format!("object.{}.param.{index}", id.raw()),
                Some(&label),
                value,
                (minimum..=maximum, field.logarithmic),
                &readout,
                move |value: f32| {
                    let mut next = params;
                    next.set_value(index, value.clamp(minimum, maximum));
                    Command::SetObjectParams {
                        set: id,
                        params: next,
                    }
                },
            ));
            index += 1;
        }
    }
    children
}

fn lateral_pair(fields: &[ParamField], index: usize) -> bool {
    fields[index].axis == ParamAxis::X
        && fields
            .get(index + 1)
            .is_some_and(|field| field.axis == ParamAxis::Y)
}

fn axis_index(axis: ParamAxis) -> usize {
    match axis {
        ParamAxis::X | ParamAxis::Scalar => 0,
        ParamAxis::Y => 1,
        ParamAxis::Z => 2,
    }
}

fn limited(
    kind: ObjectKind,
    params: ObjectParams,
    spacing: Spacing,
    index: usize,
    axis: usize,
) -> Option<(f32, Limit)> {
    let (value, limit) = match (kind, params) {
        (ObjectKind::Spots, ObjectParams::Spots(params)) if index <= 2 => {
            let applied = grana_analysis::applied::spot(spacing, params.diameter());
            axis_applied(applied.applied(), applied.limits(), axis)?
        }
        (ObjectKind::Surfaces, ObjectParams::Surfaces(params)) if (1..=3).contains(&index) => {
            let applied = grana_analysis::applied::grain(spacing, params.grain());
            axis_applied(applied.applied(), applied.limits(), axis)?
        }
        (ObjectKind::Surfaces, ObjectParams::Surfaces(params)) if index == 6 || index == 7 => {
            let requested = if index == 6 {
                params.opening()
            } else {
                params.closing()
            };
            let applied = grana_analysis::applied::radius(spacing, requested)?;
            (applied.value(), applied.limit())
        }
        (ObjectKind::Cells, ObjectParams::Cells(params)) if (1..=3).contains(&index) => {
            let applied = grana_analysis::applied::nucleus(spacing, params.grain());
            axis_applied(applied.applied(), applied.limits(), axis)?
        }
        _ => return None,
    };
    limit.map(|limit| (value, limit))
}

fn axis_applied(
    values: [f32; 3],
    limits: [Option<Limit>; 3],
    axis: usize,
) -> Option<(f32, Option<Limit>)> {
    Some((
        values.get(axis).copied()?,
        limits.get(axis).copied().flatten(),
    ))
}

fn readout_text(
    language: Language,
    requested: f32,
    value: f32,
    applied: Option<(f32, Limit)>,
    unit: Dimension,
    space: Space,
) -> String {
    let suffix = unit.suffix(space);
    match applied {
        Some((applied, limit)) => format!(
            "{requested:.3} → {applied:.3}{suffix} · {}",
            limit_label(language, limit)
        ),
        None => format!("{value:.3}{suffix}"),
    }
}

fn limit_label(language: Language, limit: Limit) -> &'static str {
    match limit {
        Limit::Grain => grana_i18n::object::grain_limit(language),
        Limit::Radius => grana_i18n::object::radius_limit(language),
        Limit::Floor => grana_i18n::object::voxel_floor(language),
        Limit::Ceiling => grana_i18n::object::sigma_ceiling(language),
        Limit::Step => grana_i18n::object::step_limit(language),
    }
}

pub(super) fn capitalized(label: &str) -> String {
    let mut characters = label.chars();
    match characters.next() {
        Some(first) => first.to_uppercase().collect::<String>() + characters.as_str(),
        None => String::new(),
    }
}

pub(super) fn bounds(field: &ParamField, spacing: Spacing, world: f32) -> (f32, f32) {
    (
        scale(field.minimum, field.axis, spacing, world),
        scale(field.maximum, field.axis, spacing, world),
    )
}

fn pair_bounds(field: &ParamField, spacing: Spacing, world: f32) -> (f32, f32) {
    let voxel = spacing.x().max(spacing.y());
    let apply = |scale: ParamScale| match scale {
        ParamScale::Voxel(factor) => factor * voxel,
        ParamScale::World(fraction) => fraction * world,
        ParamScale::Absolute(value) => value,
    };
    (apply(field.minimum), apply(field.maximum))
}

pub(super) fn scale(scale: ParamScale, axis: ParamAxis, spacing: Spacing, world: f32) -> f32 {
    let voxel = match axis {
        ParamAxis::X => spacing.x(),
        ParamAxis::Y => spacing.y(),
        ParamAxis::Z => spacing.z(),
        ParamAxis::Scalar => spacing.min_element(),
    };
    match scale {
        ParamScale::Voxel(factor) => factor * voxel,
        ParamScale::World(fraction) => fraction * world,
        ParamScale::Absolute(value) => value,
    }
}

pub(super) fn detect<'a>(
    ctx: &mut BuildContext<'_, Message>,
    state: &'a View<'a>,
    id: ObjectSetId,
    kind: ObjectKind,
    frames: u32,
) -> Element<'a, Message> {
    let root = state.scene.detection_root(id).unwrap_or(id);
    let root_name = state
        .scene
        .objects
        .get(root)
        .map_or_else(String::new, |set| set.name().to_string());
    let language = ctx.language();
    let running = view::progress(state.jobs, Job::Detect(root))
        .map(|running| (Job::Detect(root), running))
        .or_else(|| {
            view::progress(state.jobs, Job::Recut(root)).map(|running| (Job::Recut(root), running))
        });
    match running {
        Some((job, running)) => {
            let fraction = if running.total > 0 {
                running.done as f32 / running.total as f32
            } else {
                0.0
            };
            let progress = ctx.task_progress(
                &view::progress_caption(language, kind, job, running, frames),
                fraction,
                width(),
            );
            let cancel = view::button_with(
                ctx,
                grana_i18n::common::cancel(language),
                Role::SurfaceHigh,
                Length::Fill,
            )
            .press(Message::Command(Command::CancelDetect(id)));
            grana_ui::column().gap(6.0).children([progress, cancel])
        }
        None => {
            let label = if root == id {
                grana_i18n::object::detect(language).to_string()
            } else {
                grana_i18n::object::detect_root(language, &root_name)
            };
            view::button_with(ctx, &label, Role::Filled, Length::Fill)
                .press(Message::Command(Command::Detect(id)))
        }
    }
}

pub(super) fn importing<'a>(
    ctx: &mut BuildContext<'_, Message>,
    state: &'a View<'a>,
    id: ObjectSetId,
    kind: ObjectKind,
) -> Vec<Element<'a, Message>> {
    let Some(running) = view::progress(state.jobs, Job::Import(id)) else {
        return Vec::new();
    };
    let language = ctx.language();
    let fraction = if running.total > 0 {
        running.done as f32 / running.total as f32
    } else {
        0.0
    };
    let progress = ctx.task_progress(
        &view::progress_caption(
            language,
            kind,
            Job::Import(id),
            running,
            state.scene.frame_count(),
        ),
        fraction,
        width(),
    );
    let cancel = view::button_with(
        ctx,
        grana_i18n::common::cancel(language),
        Role::SurfaceHigh,
        Length::Fill,
    )
    .press(Message::Command(Command::CancelDetect(id)));
    vec![progress, cancel]
}

pub(super) fn seeds<'a>(
    ctx: &mut BuildContext<'_, Message>,
    state: &'a View<'a>,
    id: ObjectSetId,
) -> Vec<Element<'a, Message>> {
    let theme = *ctx.theme();
    let language = ctx.language();
    let source = state.scene.seed_source(id);
    let count = state.scene.seed_count(id);
    let kind = state
        .scene
        .objects
        .get(id)
        .map_or(ObjectKind::Surfaces, |set| set.kind());
    let nucleus_source = kind == ObjectKind::Cells;
    let candidates = state
        .scene
        .objects
        .iter()
        .filter(|set| set.id() != id && (set.detected() > 0 || Some(set.id()) == source))
        .filter(|set| !nucleus_source || set.kind() == ObjectKind::Surfaces)
        .filter(|set| !state.scene.depends_on(set.id(), id))
        .map(|set| (set.id(), set.name().to_string()))
        .collect::<Vec<_>>();
    let mut options = Vec::new();
    if !nucleus_source {
        options.push((
            0usize,
            grana_i18n::object::manual_seeds(language).to_string(),
        ));
    }
    options.extend(
        candidates
            .iter()
            .enumerate()
            .map(|(index, (_, name))| (index + 1, grana_i18n::object::from_source(language, name))),
    );
    let selected = source.and_then(|source| {
        candidates
            .iter()
            .position(|(candidate, _)| *candidate == source)
            .map(|position| position + 1)
    });
    let mut children = Vec::new();
    let choose = {
        let candidates = candidates.clone();
        move |index: usize| {
            let chosen = (index > 0).then(|| candidates[index - 1].0);
            Message::Command(Command::SetSeedSource {
                set: id,
                source: chosen,
            })
        }
    };
    let fallback = options.first().map(|(index, _)| *index);
    children.push(crate::inspector::form_combo(
        ctx,
        &format!("object.{}.seed.source", id.raw()),
        grana_i18n::object::seeds(language),
        &options,
        selected.or(fallback),
        width() - crate::panel::FORM_LABEL,
        choose,
    ));
    if let Some(source) = source {
        let name = candidates
            .iter()
            .find(|(candidate, _)| *candidate == source)
            .map_or_else(
                || grana_i18n::object::seed_source(language),
                |(_, name)| name.as_str(),
            );
        children.push(view::labelled(
            ctx,
            grana_i18n::object::active_seeds(language),
            &grana_i18n::object::active_seeds_detail(language, count, name),
        ));
        return children;
    }
    if nucleus_source {
        return children;
    }
    let armed = state.workspace.seed == Some(id);
    let control = theme.metrics.control_height();
    let placed = view::caption(ctx, &grana_i18n::object::placed(language, count)).centered(control);
    let place = view::button(
        ctx,
        if armed {
            grana_i18n::object::stop_placing(language)
        } else {
            grana_i18n::object::place_seeds(language)
        },
        if armed {
            Role::Tonal
        } else {
            Role::SurfaceHigh
        },
    )
    .press(Message::SetSeed((!armed).then_some(id)));
    let mut cell = vec![placed, place];
    if count > 0 {
        cell.push(clear_seeds(ctx, id).centered(control));
    }
    let row = grana_ui::row().gap(6.0).align(Align::Center).children(cell);
    children.push(view::form_row(
        ctx,
        grana_i18n::object::manual(language),
        row,
    ));
    children
}

pub(super) fn clear_seeds<'a>(
    ctx: &mut BuildContext<'_, Message>,
    id: ObjectSetId,
) -> Element<'a, Message> {
    let language = ctx.language();
    view::icon_button(
        ctx,
        &format!("object.{}.seed.clear", id.raw()),
        Icon::Trash,
        24.0,
        Role::Standard,
        grana_i18n::object::clear_seeds(language),
        Message::Command(Command::ClearSeeds(id)),
    )
}

pub(super) fn summary<'a>(
    ctx: &mut BuildContext<'_, Message>,
    kind: ObjectKind,
    current: Option<usize>,
    mean: Option<f32>,
    detected: usize,
    frames: u32,
    time: u32,
) -> Option<Element<'a, Message>> {
    let language = ctx.language();
    match current {
        Some(count) => {
            let noun = count_noun(language, kind);
            let mut text = grana_i18n::object::summary_count(language, count, noun);
            if let Some(mean) = mean {
                let contrast = capitalized(
                    &grana_i18n::measure::term(language, "contrast")
                        .unwrap_or_else(|| "contrast".to_string()),
                );
                text.push_str(&grana_i18n::object::summary_contrast(
                    language, &contrast, mean,
                ));
            }
            Some(view::caption(ctx, &text))
        }
        None if detected == 0 => None,
        None => Some(view::weak(
            ctx,
            &grana_i18n::object::no_objects_frame(language, time + 1, frames),
        )),
    }
}
