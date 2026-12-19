use super::*;

pub(super) fn header_row<'a>(
    ctx: &mut BuildContext<'_, Message>,
    state: &'a View<'a>,
    id: ObjectSetId,
    position: usize,
    sets: usize,
) -> Element<'a, Message> {
    let Some(set) = state.scene.objects.get(id) else {
        return crate::inspector::hidden();
    };
    let theme = *ctx.theme();
    let palette = theme.palette;
    let raw = id.raw();
    let name = set.name().to_string();
    let kind = set.kind();
    let channel = set.channel();
    let imported = set.provenance().is_imported();
    let channel_name = state
        .scene
        .detection_root(id)
        .and_then(|root| state.scene.objects.get(root))
        .and_then(|root| root.provenance().label())
        .map_or_else(
            || state.scene.dataset.channels()[channel].name().to_string(),
            str::to_string,
        );
    let tint = Color::from_rgb_f32(set.color());
    let visible = set.visible();
    let detected = set.detected();
    let hidden = set.hidden_count();
    let frames = state.scene.frame_count();
    let time = state.scene.time();
    let current = set.frame_handle(time).map(|frame| frame.objects());
    let expanded = state.workspace.expanded(id);
    let width = width();
    let language = ctx.language();
    let base = Key::new("object").with(raw);
    let name_key = base.then("name");
    let editing = ctx.is_editing(name_key) || state.workspace.renaming == Some(id);
    let arrow = ctx.animate(
        base.then("arrow").id(),
        if expanded { 1.0 } else { 0.0 },
        Motion::spatial_fast(),
    );
    let subtitle = match current {
        Some(count) => {
            let noun = count_noun(language, kind);
            if frames > 1 {
                grana_i18n::object::header_frames(language, &channel_name, count, noun, detected)
            } else {
                grana_i18n::object::header_single(language, &channel_name, count, noun)
            }
        }
        None if detected > 0 => grana_i18n::object::header_empty(language, &channel_name, time + 1),
        None if imported => grana_i18n::object::ready_import(language, &channel_name),
        None => grana_i18n::object::ready_detect(language, &channel_name),
    };
    let subtitle = if hidden > 0 {
        format!(
            "{subtitle}{}",
            grana_i18n::object::hidden_suffix(language, hidden)
        )
    } else {
        subtitle
    };
    let name_style = TextStyle::new(theme.font(Level::Title), palette.on_surface()).truncating();
    let subtitle_style =
        TextStyle::new(theme.font(Level::Caption), palette.on_surface_variant()).truncating();
    let toggle = move || Message::ExpandObject {
        set: id,
        open: !expanded,
    };
    let body = grana_ui::canvas(Length::Fixed(38.0), HEADER)
        .view(tint, move |_, painter, info| {
            let rect = info.rect;
            let tile = Rect::from_center_size(
                Vec2::new(rect.min.x + 15.0, rect.center().y),
                Vec2::splat(30.0),
            );
            painter.rect(tile, Corners::all(10.0), tint.with_alpha(0.20));
            icon::paint(
                kind_icon(kind),
                painter,
                tile.center(),
                18.0,
                tint,
                IconStyle::REGULAR,
            );
        })
        .key(base.then("header.icon"))
        .press(toggle());
    let text_width = width - 128.0;
    let text = if editing {
        let current_name = name.clone();
        grana_ui::widget::text_field(&name, name_style, text_width, false)
            .key(name_key)
            .editing(true)
            .on_commit(move |text: &str| {
                let next = text.trim().to_string();
                if next == current_name {
                    Message::EndRename
                } else {
                    Message::RenameObject {
                        set: id,
                        name: next,
                    }
                }
            })
            .on_cancel(|| Message::EndRename)
    } else {
        let title = name.clone();
        grana_ui::canvas(Length::Fixed(text_width), HEADER)
            .view(
                (title.clone(), subtitle.clone()),
                move |_, painter, info| {
                    let rect = info.rect;
                    painter.text_in(
                        Rect::from_min_max(
                            Vec2::new(rect.min.x, rect.min.y + 1.0),
                            Vec2::new(rect.max.x, rect.center().y + 1.0),
                        ),
                        &title,
                        name_style,
                        Align::Center,
                    );
                    painter.text_in(
                        Rect::from_min_max(Vec2::new(rect.min.x, rect.center().y + 2.0), rect.max),
                        &subtitle,
                        subtitle_style,
                        Align::Center,
                    );
                },
            )
            .key(base.then("header.text"))
            .press(toggle())
    };
    let eye = view::icon_button(
        ctx,
        &format!("object.{raw}.visible"),
        if visible { Icon::Eye } else { Icon::EyeOff },
        26.0,
        if visible { Role::Tonal } else { Role::Standard },
        if visible {
            grana_i18n::object::hide_set(language)
        } else {
            grana_i18n::object::show_set(language)
        },
        Message::Command(Command::SetObjectVisible {
            set: id,
            visible: !visible,
        }),
    );
    let menu_name = format!("object.{raw}.menu");
    let menu_key = Key::new(&menu_name);
    let menu_button = view::icon_button(
        ctx,
        &menu_name,
        Icon::Ellipsis,
        26.0,
        Role::Standard,
        grana_i18n::object::object_commands(language),
        Message::Noop,
    );
    let chevron = grana_ui::canvas(Length::Fixed(22.0), 22.0)
        .view(expanded, move |_, painter, info| {
            painter.rect(
                info.rect,
                Corners::capsule(),
                if expanded {
                    palette.secondary_container()
                } else {
                    palette.surface_container_high()
                },
            );
            icon::chevron(
                painter,
                info.rect.center(),
                16.0,
                std::f32::consts::FRAC_PI_2 * arrow,
                if expanded {
                    palette.on_secondary_container()
                } else {
                    palette.on_surface_variant()
                },
                IconStyle::REGULAR,
            );
        })
        .key(base.then("arrow.anchor"))
        .press(toggle())
        .focus_ring(Corners::capsule())
        .cursor(grana_ui::Cursor::Pointing);
    let rows = if ctx.popup_open(menu_key) {
        object_menu(ctx, state, id, position, sets)
    } else {
        Vec::new()
    };
    let menu = view::menu(ctx, menu_key, 192.0, rows);
    let row = grana_ui::row()
        .width(Length::Fixed(width))
        .height(Length::Fixed(HEADER))
        .gap(4.0)
        .align(Align::Center)
        .children([
            body,
            text.centered(HEADER),
            eye.centered(HEADER),
            menu_button.centered(HEADER),
            chevron.centered(HEADER),
        ]);
    grana_ui::column().gap(0.0).children([row, menu])
}

pub(super) fn plugin_transforms<'a>(
    ctx: &mut BuildContext<'_, Message>,
    state: &'a View<'a>,
    id: ObjectSetId,
) -> Vec<Element<'a, Message>> {
    let Some(set) = state.scene.objects.get(id) else {
        return Vec::new();
    };
    if !state.access.author() || set.kind() != ObjectKind::Spots || set.detected() == 0 {
        return Vec::new();
    }
    let language = ctx.language();
    let capability = grana_plugin_api::Capability::Transform;
    let mut rows = Vec::new();
    for entry in grana_plugin_host::Registry::installed()
        .entries()
        .into_iter()
        .filter(|entry| entry.capabilities().transform)
    {
        let values = state.workspace.plugin_values(&entry, capability);
        rows.push(view::caption(ctx, entry.name()));
        rows.extend(view::plugin_sliders(
            ctx,
            &format!("object.{}.plugin.{}", id.raw(), entry.name()),
            &entry,
            capability,
            &values,
        ));
        rows.push(
            view::button_with(
                ctx,
                &grana_i18n::object::transform_with(language, entry.name()),
                Role::SurfaceHigh,
                Length::Fill,
            )
            .press(Message::Command(Command::ApplyPluginTransform {
                set: id,
                pinned: entry.pinned(),
                params: values,
            })),
        );
    }
    rows
}

pub(super) fn object_menu<'a>(
    ctx: &mut BuildContext<'_, Message>,
    state: &'a View<'a>,
    id: ObjectSetId,
    position: usize,
    sets: usize,
) -> Vec<Element<'a, Message>> {
    let Some(set) = state.scene.objects.get(id) else {
        return Vec::new();
    };
    let kind = set.kind();
    let language = ctx.language();
    let merges = state
        .scene
        .objects
        .iter()
        .filter(|candidate| candidate.id() != id && candidate.kind() == kind)
        .map(|candidate| (candidate.id(), candidate.name().to_string()))
        .collect::<Vec<_>>();
    let authoring = state.access.author();
    let mut rows = Vec::new();
    if authoring {
        rows.push(action_row(
            ctx,
            &format!("object.{}.menu.rename", id.raw()),
            Icon::Pencil,
            grana_i18n::object::rename(language),
            Message::BeginRename(id),
        ));
        rows.push(action_row(
            ctx,
            &format!("object.{}.menu.duplicate", id.raw()),
            Icon::Layers,
            grana_i18n::object::duplicate(language),
            Message::Command(Command::DuplicateObject(id)),
        ));
    }
    if authoring && set.detected() > 0 {
        rows.push(action_row(
            ctx,
            &format!("object.{}.menu.import.table", id.raw()),
            Icon::Table,
            grana_i18n::object::import_table(language),
            Message::Command(Command::ImportTable { set: id }),
        ));
        rows.push(action_row(
            ctx,
            &format!("object.{}.menu.mask", id.raw()),
            Icon::Channel,
            grana_i18n::object::mask_channel(language),
            Message::Command(Command::AddMaskChannel { set: id }),
        ));
        rows.push(action_row(
            ctx,
            &format!("object.{}.menu.distance", id.raw()),
            Icon::Channel,
            grana_i18n::object::distance_channel(language),
            Message::Command(Command::AddSetDistanceChannel { set: id }),
        ));
        rows.push(action_row(
            ctx,
            &format!("object.{}.menu.coloc", id.raw()),
            Icon::Target,
            grana_i18n::object::colocalize_objects(language),
            Message::Command(Command::ComputeObjectColoc(id)),
        ));
    }
    if authoring && view::progress(state.jobs, Job::ObjectColoc(id)).is_some() {
        rows.push(action_row(
            ctx,
            &format!("object.{}.menu.cancel.coloc", id.raw()),
            Icon::Close,
            grana_i18n::object::cancel_object_coloc(language),
            Message::Command(Command::CancelObjectColoc(id)),
        ));
    }
    if authoring && set.object_coloc().is_some() {
        rows.push(action_row(
            ctx,
            &format!("object.{}.menu.clear.coloc", id.raw()),
            Icon::Reset,
            grana_i18n::object::clear_object_coloc(language),
            Message::Command(Command::ClearObjectColoc(id)),
        ));
    }
    if authoring && state.scene.distance_profile(id).is_some() {
        rows.push(action_row(
            ctx,
            &format!("object.{}.menu.clear.distance", id.raw()),
            Icon::Reset,
            grana_i18n::distance::clear(language),
            Message::Command(Command::ClearDistanceProfile(id)),
        ));
    }
    if authoring && kind == ObjectKind::Filaments {
        let label = if set.detected() == 0 {
            grana_i18n::object::draw_filaments(language)
        } else {
            grana_i18n::object::edit_filaments(language)
        };
        rows.push(action_row(
            ctx,
            &format!("object.{}.menu.filament", id.raw()),
            Icon::Pencil,
            label,
            Message::ArmFilament(id),
        ));
    }
    if authoring
        && matches!(kind, ObjectKind::Surfaces | ObjectKind::Cells)
        && set.detected() > 0
        && set.provenance().editing().is_none()
    {
        rows.push(action_row(
            ctx,
            &format!("object.{}.menu.paint", id.raw()),
            Icon::Pencil,
            grana_i18n::object::paint_mask(language),
            Message::ArmMask(id),
        ));
    }
    if authoring && set.provenance().masking().is_some() {
        rows.push(action_row(
            ctx,
            &format!("object.{}.menu.clear.mask", id.raw()),
            Icon::Reset,
            grana_i18n::object::clear_mask_edits(language),
            Message::Command(Command::ClearMask(id)),
        ));
    }
    if kind == ObjectKind::Spots && set.localization().is_some() {
        rows.push(action_row(
            ctx,
            &format!("object.{}.menu.localization.drift", id.raw()),
            Icon::Target,
            grana_i18n::object::correct_localization_drift(language),
            Message::Command(Command::ComputeLocalizationDrift(id)),
        ));
    }
    if authoring && !merges.is_empty() {
        rows.push(grana_ui::spacer(8.0));
        rows.push(view::caption(ctx, grana_i18n::object::merge_into(language)));
        for (index, (candidate, label)) in merges.iter().enumerate() {
            rows.push(view::menu_row(
                ctx,
                &format!("object.{}.merge.{index}", id.raw()),
                label,
                false,
                Some(Message::Command(Command::MergeObjects {
                    source: id,
                    target: *candidate,
                })),
            ));
        }
    }
    if authoring {
        rows.extend(object_edit_rows(ctx, state, id, set));
        rows.push(grana_ui::spacer(8.0));
        if position > 0 {
            rows.push(action_row(
                ctx,
                &format!("object.{}.menu.up", id.raw()),
                Icon::ChevronUp,
                grana_i18n::object::move_up(language),
                Message::Command(Command::ReorderObject {
                    set: id,
                    index: position - 1,
                }),
            ));
        }
        if position + 1 < sets {
            rows.push(action_row(
                ctx,
                &format!("object.{}.menu.down", id.raw()),
                Icon::ChevronDown,
                grana_i18n::object::move_down(language),
                Message::Command(Command::ReorderObject {
                    set: id,
                    index: position + 1,
                }),
            ));
        }
        rows.push(action_row(
            ctx,
            &format!("object.{}.menu.remove", id.raw()),
            Icon::Trash,
            grana_i18n::object::delete_set(language),
            Message::Command(Command::RemoveObject(id)),
        ));
    }
    rows
}

const MERGE_CANDIDATES: usize = 8;

pub(super) fn object_edit_rows<'a>(
    ctx: &mut BuildContext<'_, Message>,
    state: &'a View<'a>,
    id: ObjectSetId,
    set: &ObjectSet,
) -> Vec<Element<'a, Message>> {
    if set.kind() != ObjectKind::Surfaces {
        return Vec::new();
    }
    let language = ctx.language();
    let mut selected = state
        .scene
        .selections()
        .iter()
        .filter(|selection| selection.set == id)
        .filter_map(|selection| match selection.item {
            Item::Object(id) => Some(id),
            Item::Track(_) => None,
        })
        .collect::<Vec<_>>();
    selected.sort_unstable();
    selected.dedup();
    if selected.is_empty() {
        return Vec::new();
    }
    let time = state.scene.time();
    let handle = set.frame_handle(time);
    let Some(frame) = handle.as_ref().and_then(|frame| frame.resident_frame()) else {
        return Vec::new();
    };
    let ObjectFrame::Surfaces(surfaces) = frame else {
        return Vec::new();
    };
    if !surfaces.cuttable() {
        return Vec::new();
    }
    let mut rows = vec![
        grana_ui::spacer(8.0),
        view::caption(ctx, grana_i18n::object::edit_objects(language)),
    ];
    if selected.len() > 1 {
        rows.push(view::menu_row(
            ctx,
            &format!("object.{}.edit.merge.selected", id.raw()),
            &grana_i18n::object::merge_selected(language, selected.len()),
            false,
            Some(Message::Command(Command::MergeSurfaces {
                set: id,
                time,
                objects: selected.clone(),
            })),
        ));
        return rows;
    }
    let object = selected[0];
    let Some(at) = surfaces.index_of(object) else {
        return rows;
    };
    let Some(origin) = surfaces
        .objects()
        .get(at)
        .map(|statistics| statistics.centroid())
    else {
        return rows;
    };
    let mut neighbours = surfaces
        .objects()
        .iter()
        .enumerate()
        .filter(|(index, _)| *index != at)
        .map(|(index, statistics)| (index, squared(&origin, &statistics.centroid())))
        .collect::<Vec<_>>();
    let keep = MERGE_CANDIDATES.min(neighbours.len());
    if keep > 0 {
        if keep < neighbours.len() {
            neighbours.select_nth_unstable_by(keep - 1, |left, right| {
                left.1.total_cmp(&right.1).then(left.0.cmp(&right.0))
            });
        }
        neighbours.truncate(keep);
        neighbours.sort_by(|left, right| left.1.total_cmp(&right.1).then(left.0.cmp(&right.0)));
    }
    for (index, (candidate, _)) in neighbours.iter().take(MERGE_CANDIDATES).enumerate() {
        let Some(candidate) = surfaces.id(*candidate) else {
            continue;
        };
        rows.push(view::menu_row(
            ctx,
            &format!("object.{}.edit.merge.{index}", id.raw()),
            &grana_i18n::object::merge_into_object(language, candidate.raw() as usize),
            false,
            Some(Message::Command(Command::MergeSurfaces {
                set: id,
                time,
                objects: vec![object, candidate],
            })),
        ));
    }
    rows.push(view::menu_row(
        ctx,
        &format!("object.{}.edit.split", id.raw()),
        grana_i18n::object::split_object(language),
        false,
        Some(Message::Command(Command::SplitSurface {
            set: id,
            time,
            object,
        })),
    ));
    rows
}

pub(super) fn squared(left: &[f32; 3], right: &[f32; 3]) -> f32 {
    left.iter()
        .zip(right)
        .map(|(left, right)| (left - right) * (left - right))
        .sum()
}
