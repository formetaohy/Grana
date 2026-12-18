use super::*;

struct ChildHit {
    set: ObjectSetId,
    object: grana_object::ObjectId,
    offset: f32,
    label: String,
}

pub(super) fn controls<'a>(
    ctx: &mut BuildContext<'_, Message>,
    state: &'a View<'a>,
    id: ObjectSetId,
    time: u32,
) -> Vec<Element<'a, Message>> {
    let Some(selection) = state.scene.selection() else {
        return Vec::new();
    };
    if selection.set != id {
        return Vec::new();
    }
    let Item::Object(object) = selection.item else {
        return Vec::new();
    };
    let Some(set) = state.scene.objects.get(id) else {
        return Vec::new();
    };
    let Some(frame) = set.frame_shared(time).ok().flatten() else {
        return Vec::new();
    };
    if frame.index_of(object).is_none() {
        return Vec::new();
    }
    let language = ctx.language();
    let unit = grana_measure::Unit::length(state.scene.space()).suffix();
    let mut children = vec![view::section_header(
        ctx,
        grana_i18n::morph::morphology(language),
        None,
    )];
    let profiles = state
        .scene
        .profiles
        .for_object(id, time, object)
        .map(|(profile_id, profile)| (profile_id, profile.clone()))
        .collect::<Vec<_>>();
    if state.access.author() {
        children.push(
            view::button_with(
                ctx,
                grana_i18n::morph::add_profile(language),
                Role::SurfaceHigh,
                Length::Fill,
            )
            .named(&format!("morph.{}.add", id.raw()))
            .press(Message::Command(Command::CreateMorphProfile {
                set: id,
                frame: time,
                object,
                axis: grana_scene::MorphAxis::Principal,
            })),
        );
    }
    for (profile_id, profile) in profiles {
        let raw = profile_id.raw();
        let detail = grana_i18n::morph::profile_detail(
            language,
            axis_label(language, profile.axis()),
            profile.length(),
            unit,
        );
        children.push(view::labelled(
            ctx,
            grana_i18n::morph::profile_axis(language),
            &detail,
        ));
        let axes = [grana_i18n::morph::principal(language), "X", "Y", "Z"];
        let active = match profile.axis() {
            grana_scene::MorphAxis::Principal | grana_scene::MorphAxis::Custom(_) => 0,
            grana_scene::MorphAxis::X => 1,
            grana_scene::MorphAxis::Y => 2,
            grana_scene::MorphAxis::Z => 3,
        };
        children.push(view::segmented(
            ctx,
            &format!("morph.{raw}.axis"),
            &axes,
            active,
            move |index| {
                Message::Command(Command::SetMorphAxis {
                    id: profile_id,
                    axis: grana_scene::MorphAxis::ALL[index],
                })
            },
        ));
        children.push(width_chart(ctx, state, &profile));
        let station = profile.station();
        let last = profile.samples().len().saturating_sub(1) as f32;
        let readout_label = grana_i18n::morph::section(language);
        let readout =
            grana_i18n::morph::section_readout(language, profile.offset(), profile.width(), unit);
        children.push(view::slider_event(
            ctx,
            &format!("morph.{raw}.station"),
            Some(readout_label),
            station as f32,
            0.0..=last,
            &readout,
            move |value| {
                Message::Command(Command::SetMorphStation {
                    id: profile_id,
                    station: value.round() as usize,
                })
            },
        ));
        children.push(contour_art(ctx, &profile, raw));
        let hits = child_hits(state, id, object, time, &profile);
        if !hits.is_empty() {
            children.push(view::section_header(
                ctx,
                grana_i18n::morph::child_objects(language),
                Some(&hits.len().to_string()),
            ));
            for (index, hit) in hits.into_iter().enumerate() {
                let text = grana_i18n::morph::child_offset(
                    language,
                    &hit.label,
                    hit.object.raw(),
                    hit.offset,
                    unit,
                );
                children.push(
                    view::menu_row(
                        ctx,
                        &format!("morph.{raw}.child.{index}"),
                        &text,
                        false,
                        Some(Message::LocateMorphChild {
                            set: hit.set,
                            object: hit.object,
                            frame: time,
                        }),
                    )
                    .width(Length::Fill),
                );
            }
        }
        if state.access.author() {
            children.push(
                view::button_with(
                    ctx,
                    grana_i18n::morph::remove_profile(language),
                    Role::Error,
                    Length::Fill,
                )
                .named(&format!("morph.{raw}.remove"))
                .press(Message::Command(Command::RemoveMorphProfile {
                    id: profile_id,
                })),
            );
        }
    }
    children
}

fn axis_label(language: Language, axis: grana_scene::MorphAxis) -> &'static str {
    match axis {
        grana_scene::MorphAxis::Principal => grana_i18n::morph::principal(language),
        grana_scene::MorphAxis::X => "X",
        grana_scene::MorphAxis::Y => "Y",
        grana_scene::MorphAxis::Z => "Z",
        grana_scene::MorphAxis::Custom(_) => grana_i18n::morph::principal(language),
    }
}

fn width_chart<'a>(
    ctx: &mut BuildContext<'_, Message>,
    state: &'a View<'a>,
    profile: &grana_scene::MorphProfile,
) -> Element<'a, Message> {
    let language = ctx.language();
    let unit = grana_measure::Unit::length(state.scene.space()).suffix();
    let style_kind = grana_chart::DistributionStyle::Box;
    let (_, peak_width) = profile.peak();
    let heading = grana_chart::Heading::new(
        String::new(),
        grana_i18n::morph::width_axis(language),
        grana_i18n::morph::profile_offset(language, unit),
    )
    .with_summary(grana_i18n::morph::profile_summary(
        language,
        profile.length(),
        unit,
        peak_width,
    ))
    .with_language(language);
    let top = profile
        .samples()
        .iter()
        .map(|sample| sample.width())
        .fold(0.0f32, f32::max)
        .max(1.0e-4);
    let points = profile
        .samples()
        .iter()
        .map(|sample| grana_chart::CurvePoint {
            x: sample.offset(),
            value: sample.width(),
            lower: sample.width(),
            upper: sample.width(),
        })
        .collect::<Vec<_>>();
    let page = grana_chart::Page::Series(Box::new(grana_chart::SeriesPage {
        heading,
        chart: grana_chart::SeriesChart {
            x: grana_chart::Axis::new(0.0, profile.length().max(1.0e-4), 5),
            y: grana_chart::Axis::new(0.0, top, 4),
            curves: vec![grana_chart::Curve::new(String::new(), points)],
            bands: Vec::new(),
            notes: Vec::new(),
            outside: Vec::new(),
        },
        style: style_kind,
    }));
    let theme = *ctx.theme();
    let style = grana_chart::Style::card(&theme, style_kind).with_language(language);
    let digest = profile.samples().iter().fold(0u64, |hash, sample| {
        let hash = hash.rotate_left(7) ^ u64::from(sample.offset().to_bits());
        hash.rotate_left(5) ^ u64::from(sample.width().to_bits())
    });
    grana_ui::canvas(Length::Fill, 148.0).view(digest, move |_, painter, info| {
        page.paint(painter, info.rect, &style, &grana_chart::Decor::default());
    })
}

fn contour_art<'a>(
    ctx: &mut BuildContext<'_, Message>,
    profile: &grana_scene::MorphProfile,
    raw: u64,
) -> Element<'a, Message> {
    let language = ctx.language();
    let theme = *ctx.theme();
    let palette = theme.palette;
    let loops = profile.contours().to_vec();
    let empty = grana_i18n::morph::no_contour(language).to_string();
    let digest = loops.iter().fold(0x9e3779b97f4a7c15u64, |hash, contour| {
        let hash = hash.rotate_left(7) ^ contour.len() as u64;
        contour.iter().fold(hash, |hash, point| {
            let hash = hash.rotate_left(5) ^ u64::from(point[0].to_bits());
            hash.rotate_left(3) ^ u64::from(point[1].to_bits())
        })
    });
    grana_ui::canvas(Length::Fill, 132.0)
        .view(digest, move |_, painter, info| {
            let rect = info.rect;
            painter.rect(rect, Corners::all(8.0), palette.surface_container_high());
            if loops.is_empty() {
                painter.text_in(
                    rect,
                    &empty,
                    TextStyle::new(theme.font(Level::Caption), palette.on_surface_variant()),
                    Align::Center,
                );
                return;
            }
            let mut low = [f32::INFINITY; 2];
            let mut high = [f32::NEG_INFINITY; 2];
            for point in loops.iter().flatten() {
                for axis in 0..2 {
                    low[axis] = low[axis].min(point[axis]);
                    high[axis] = high[axis].max(point[axis]);
                }
            }
            let span = [(high[0] - low[0]).max(0.0), (high[1] - low[1]).max(0.0)];
            let extent = span[0].max(span[1]).max(1.0e-6);
            let scale = ((rect.width().min(rect.height()) - 24.0) / extent).max(1.0);
            let center = [0.5 * (low[0] + high[0]), 0.5 * (low[1] + high[1])];
            let map = |point: [f32; 2]| {
                Vec2::new(
                    rect.center().x + (point[0] - center[0]) * scale,
                    rect.center().y - (point[1] - center[1]) * scale,
                )
            };
            painter.segment(
                Vec2::new(rect.min.x + 12.0, rect.center().y),
                Vec2::new(rect.max.x - 12.0, rect.center().y),
                0.8,
                palette.outline().with_alpha(0.22),
            );
            painter.segment(
                Vec2::new(rect.center().x, rect.min.y + 12.0),
                Vec2::new(rect.center().x, rect.max.y - 12.0),
                0.8,
                palette.outline().with_alpha(0.22),
            );
            for contour in &loops {
                for index in 0..contour.len() {
                    let from = map(contour[index]);
                    let to = map(contour[(index + 1) % contour.len()]);
                    painter.segment(from, to, 1.5, palette.primary());
                }
            }
        })
        .key(Key::new(format!("morph.contour.{raw}")))
}

fn child_hits(
    state: &View<'_>,
    parent: ObjectSetId,
    parent_object: grana_object::ObjectId,
    time: u32,
    profile: &grana_scene::MorphProfile,
) -> Vec<ChildHit> {
    let direction = glam::Vec3::from(profile.direction());
    let start = glam::Vec3::from(profile.start());
    let length = profile.length();
    let mut hits = Vec::new();
    for child in state.scene.objects.child_sets(parent) {
        let Some(child_set) = state.scene.objects.get(child) else {
            continue;
        };
        let Some(relation) = child_set.relation(parent, 0) else {
            continue;
        };
        let Some(relation_frame) = relation.frame(time) else {
            continue;
        };
        let Ok(Some(frame)) = child_set.frame_shared(time) else {
            continue;
        };
        let centroids = frame.centroids();
        for (index, centroid) in centroids.iter().enumerate() {
            let Some(child_id) = frame.id_of(index) else {
                continue;
            };
            let Some(reading) = relation_frame.reading(child_id) else {
                continue;
            };
            if reading.inside() <= 0.0 || reading.partner() != Some(parent_object) {
                continue;
            }
            let offset = (glam::Vec3::from(*centroid) - start).dot(direction);
            if offset < -1.0e-4 || offset > length + 1.0e-4 {
                continue;
            }
            hits.push(ChildHit {
                set: child,
                object: child_id,
                offset: offset.clamp(0.0, length),
                label: child_set.name().to_string(),
            });
        }
    }
    hits.sort_by(|left, right| {
        left.offset
            .total_cmp(&right.offset)
            .then_with(|| left.set.cmp(&right.set))
            .then_with(|| left.object.cmp(&right.object))
    });
    hits.truncate(16);
    hits
}
