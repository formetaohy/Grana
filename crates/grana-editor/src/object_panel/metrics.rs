use super::*;

pub(super) fn label_metrics(
    language: Language,
    scene: &Scene,
    set: &ObjectSet,
) -> Vec<(Option<ObjectColor>, String)> {
    let channels = scene
        .dataset
        .channels()
        .iter()
        .map(|channel| channel.name().to_string())
        .collect::<Vec<_>>();
    let mut options = vec![(None, grana_i18n::object::number(language).to_string())];
    options.extend(set.colorable_measurements().into_iter().map(|measurement| {
        (
            Some(ObjectColor::Measurement(measurement)),
            crate::text::column(language, &measurement.label(&channels)),
        )
    }));
    for relation in set.relations() {
        let Some(target) = scene.objects.get(relation.target()) else {
            continue;
        };
        for field in RelationField::CONTINUOUS {
            let field_label = grana_i18n::measure::term(language, field.label())
                .unwrap_or_else(|| field.label().to_string());
            let mut label = format!("{} {}", target.name(), field_label);
            if relation.shift() != 0 {
                label.push_str(&format!(" · t{:+}", relation.shift()));
            }
            options.push((
                Some(ObjectColor::Relation {
                    target: relation.target(),
                    field,
                    shift: relation.shift(),
                }),
                label,
            ));
        }
    }
    options.extend(
        set.external_columns()
            .iter()
            .enumerate()
            .filter(|(_, column)| column.is_categorical())
            .map(|(index, column)| {
                (
                    Some(ObjectColor::External(index as u32)),
                    grana_i18n::measure::column(language, column.label()),
                )
            }),
    );
    options.extend(
        set.formula_columns()
            .iter()
            .enumerate()
            .map(|(index, formula)| {
                (
                    Some(ObjectColor::Formula(index as u32)),
                    grana_i18n::measure::column(language, formula.label()),
                )
            }),
    );
    options.extend(
        child_metrics(language, scene, set, &channels)
            .into_iter()
            .map(|(metric, label)| (Some(metric), label)),
    );
    if set.classifier().is_some() {
        options.push((
            Some(ObjectColor::ClassifierClass),
            grana_i18n::object::classifier_class(language).to_string(),
        ));
        options.push((
            Some(ObjectColor::ClassifierProbability),
            grana_i18n::object::classifier_probability(language).to_string(),
        ));
    }
    options
}

pub(super) fn coloc_metrics(
    language: Language,
    set: &ObjectSet,
    channels: &[String],
) -> Vec<(ObjectColor, String)> {
    let Some(coloc) = set.object_coloc() else {
        return Vec::new();
    };
    let pair = coloc.pair();
    let name = |channel: usize| {
        channels
            .get(channel)
            .map_or_else(|| channel.to_string(), Clone::clone)
    };
    let (a, b) = (name(pair.a()), name(pair.b()));
    ColocMetric::ALL
        .into_iter()
        .map(|metric| {
            let label = match metric {
                ColocMetric::Pearson | ColocMetric::Spearman | ColocMetric::Icq => metric.label(),
                ColocMetric::Overlap => grana_i18n::object::overlap(language),
            };
            (
                ObjectColor::Coloc { pair, metric },
                format!("{label} {a}/{b}"),
            )
        })
        .collect()
}

pub(super) fn child_metrics(
    language: Language,
    scene: &Scene,
    set: &ObjectSet,
    names: &[String],
) -> Vec<(ObjectColor, String)> {
    let mut options = Vec::new();
    for child in scene.child_sets(set.id()) {
        let Some(child) = scene.objects.get(child) else {
            continue;
        };
        for field in child.child_fields() {
            let label = match field {
                ChildField::Count => grana_i18n::object::count(language).to_string(),
                ChildField::Stat { .. } => crate::text::column(language, &field.label(names)),
            };
            options.push((
                ObjectColor::Child {
                    target: child.id(),
                    field,
                },
                format!("{} · {label}", child.name()),
            ));
        }
    }
    options
}

pub(super) fn children_section<'a>(
    ctx: &mut BuildContext<'_, Message>,
    state: &'a View<'a>,
    id: ObjectSetId,
) -> Vec<Element<'a, Message>> {
    let children = state.scene.child_sets(id);
    if children.is_empty() {
        return Vec::new();
    }
    let salt = format!("object.{}.children", id.raw());
    let key = Key::new(&salt);
    let open = state.workspace.disclosures.is_open(key);
    let language = ctx.language();
    let mut elements = Vec::new();
    if open {
        for child in children {
            let Some(set) = state.scene.objects.get(child) else {
                continue;
            };
            let text = match state.scene.child_count(id, child) {
                Ok(Some(count)) => grana_i18n::object::child_inside(language, set.name(), count),
                Ok(None) => set.name().to_string(),
                Err(fault) => fault.to_string(),
            };
            elements.push(view::labelled(
                ctx,
                grana_i18n::object::child(language),
                &text,
            ));
        }
    }
    vec![crate::inspector::disclosure(
        ctx,
        &salt,
        grana_i18n::object::children(language),
        open,
        elements,
    )]
}

pub(super) fn measure<'a>(
    ctx: &mut BuildContext<'_, Message>,
    state: &'a View<'a>,
    id: ObjectSetId,
    time: u32,
) -> Vec<Element<'a, Message>> {
    let Some(object_id) = state.scene.selection().and_then(|selection| {
        (selection.set == id)
            .then_some(selection.item)
            .and_then(|item| match item {
                Item::Object(id) => Some(id),
                Item::Track(_) => None,
            })
    }) else {
        return Vec::new();
    };
    let Some(set) = state.scene.objects.get(id) else {
        return Vec::new();
    };
    let step = set.sholl_step();
    let frame = match set.frame_shared(time) {
        Ok(Some(frame)) => frame,
        Ok(None) => return Vec::new(),
        Err(fault) => {
            return vec![view::labelled(
                ctx,
                &grana_i18n::object::property(ctx.language(), "Object"),
                &fault.to_string(),
            )];
        }
    };
    let frame = frame.clone();
    let Some(index) = frame.index_of(object_id) else {
        return Vec::new();
    };
    let channel = state
        .scene
        .objects
        .get(id)
        .map_or(0, |object| object.channel());
    let language = ctx.language();
    let property = |english: &str| grana_i18n::object::property(language, english);
    let length = grana_measure::Unit::length(state.scene.space()).suffix();
    let area = grana_measure::Unit::area(state.scene.space()).suffix();
    let volume = grana_measure::Unit::volume(state.scene.space()).suffix();
    let mut children = vec![view::section_header(
        ctx,
        grana_i18n::object::selected_object(language),
        None,
    )];
    let mut sholl = None;
    let mut spines = None;
    let rows = match frame.as_ref() {
        ObjectFrame::Spots(spots) => {
            let Some(spot) = spots.spots().get(index).copied() else {
                return children;
            };
            let centre = spot.center();
            let intensity = frame.intensities().object(index, channel);
            vec![
                (property("Object"), format!("#{}", object_id.raw())),
                (
                    property("Position"),
                    format!(
                        "{:.2}, {:.2}, {:.2} {length}",
                        centre[0], centre[1], centre[2]
                    ),
                ),
                (
                    property("Diameter"),
                    format!("{:.3} {length}", spot.equivalent_radius() * 2.0),
                ),
                (property("Contrast"), format!("{:.3}", spot.quality())),
                (property("Intensity"), intensity_text(intensity)),
            ]
        }
        ObjectFrame::Surfaces(surfaces) => {
            let Some(object) = surfaces.object(index) else {
                return children;
            };
            let intensity = surfaces.intensities().object(index, channel);
            let centroid = object.centroid();
            let size = object.bounds().size();
            let (diameter, hull, axes) = match object.shape() {
                Some(shape) => (
                    format!("{:.3} {length}", shape.diameter()),
                    format!("{:.2} {volume}", shape.hull_volume()),
                    {
                        let axes = shape.axes();
                        format!("{:.2} × {:.2} × {:.2} {length}", axes[0], axes[1], axes[2])
                    },
                ),
                None => ("—".to_string(), "—".to_string(), "—".to_string()),
            };
            vec![
                (property("Object"), format!("#{}", object_id.raw())),
                (
                    property("Volume"),
                    format!("{:.2} {volume}", object.volume()),
                ),
                (property("Area"), format!("{:.2} {area}", object.area())),
                (
                    property("Sphericity"),
                    format!("{:.3}", object.sphericity()),
                ),
                (property("Max diameter"), diameter),
                (property("Hull volume"), hull),
                (property("Ellipsoid axes"), axes),
                (
                    property("Centroid"),
                    format!(
                        "{:.2}, {:.2}, {:.2} {length}",
                        centroid[0], centroid[1], centroid[2]
                    ),
                ),
                (
                    property("Extent"),
                    format!("{:.2} × {:.2} × {:.2} {length}", size[0], size[1], size[2]),
                ),
                (property("Voxels"), object.voxel_count().to_string()),
                (property("Intensity"), intensity_text(intensity)),
            ]
        }
        ObjectFrame::Cells(cells) => {
            let body = cells.body(index);
            let nucleus = cells.nucleus(index);
            let intensity = cells.intensities().object(index, channel);
            let centroid = body.centroid();
            let size = body.bounds().size();
            let (diameter, hull, axes) = match body.shape() {
                Some(shape) => (
                    format!("{:.3} {length}", shape.diameter()),
                    format!("{:.2} {volume}", shape.hull_volume()),
                    {
                        let axes = shape.axes();
                        format!("{:.2} × {:.2} × {:.2} {length}", axes[0], axes[1], axes[2])
                    },
                ),
                None => ("—".to_string(), "—".to_string(), "—".to_string()),
            };
            vec![
                (property("Object"), format!("#{}", object_id.raw())),
                (property("Volume"), format!("{:.2} {volume}", body.volume())),
                (property("Area"), format!("{:.2} {area}", body.area())),
                (property("Sphericity"), format!("{:.3}", body.sphericity())),
                (property("Max diameter"), diameter),
                (property("Hull volume"), hull),
                (property("Ellipsoid axes"), axes),
                (
                    property("Nucleus volume"),
                    format!("{:.2} {volume}", nucleus.volume()),
                ),
                (
                    property("Nucleus area"),
                    format!("{:.2} {area}", nucleus.area()),
                ),
                (
                    property("Nucleus sphericity"),
                    format!("{:.3}", nucleus.sphericity()),
                ),
                (
                    property("Cytoplasm volume"),
                    format!(
                        "{:.2} {volume}",
                        (body.volume() - nucleus.volume()).max(0.0)
                    ),
                ),
                (
                    property("Nuclear ratio"),
                    format!("{:.3}", nucleus.volume() / body.volume()),
                ),
                (
                    property("Centroid"),
                    format!(
                        "{:.2}, {:.2}, {:.2} {length}",
                        centroid[0], centroid[1], centroid[2]
                    ),
                ),
                (
                    property("Extent"),
                    format!("{:.2} × {:.2} × {:.2} {length}", size[0], size[1], size[2]),
                ),
                (property("Voxels"), body.voxel_count().to_string()),
                (property("Intensity"), intensity_text(intensity)),
            ]
        }
        ObjectFrame::Spines(spines) => {
            let Some(object) = spines.object(index) else {
                return children;
            };
            let intensity = spines.intensities().object(index, channel);
            let centroid = object.centroid();
            let size = object.bounds().size();
            vec![
                (property("Object"), format!("#{}", object_id.raw())),
                (
                    property("Spine type"),
                    spine_kind_name(language, object.kind()).to_string(),
                ),
                (
                    property("Spine length"),
                    format!("{:.2} {length}", object.length()),
                ),
                (
                    property("Spine head diameter"),
                    format!("{:.2} {length}", object.head_diameter()),
                ),
                (
                    property("Spine neck diameter"),
                    format!("{:.2} {length}", object.neck_diameter()),
                ),
                (
                    property("Centroid"),
                    format!(
                        "{:.2}, {:.2}, {:.2} {length}",
                        centroid[0], centroid[1], centroid[2]
                    ),
                ),
                (
                    property("Extent"),
                    format!("{:.2} × {:.2} × {:.2} {length}", size[0], size[1], size[2]),
                ),
                (property("Intensity"), intensity_text(intensity)),
            ]
        }
        ObjectFrame::Filaments(filaments) => {
            let Some(object) = filaments.object(index) else {
                return children;
            };
            let intensity = filaments.intensities().object(index, channel);
            let centroid = object.centroid();
            let size = object.bounds().size();
            let skeleton = &filaments.skeletons()[index];
            let branching = skeleton.branching();
            sholl = skeleton.sholl(step);
            spines = skeleton.spines();
            let spine_count = spines
                .as_ref()
                .map_or_else(|| "—".to_string(), |held| held.count().to_string());
            let spine_density = spines.as_ref().map_or_else(
                || "—".to_string(),
                |held| {
                    format!(
                        "{:.4} {}",
                        held.density(),
                        grana_measure::Unit::density(state.scene.space()).suffix()
                    )
                },
            );
            let spine_length = spines
                .as_ref()
                .and_then(grana_object::SpineAnalysis::mean_length)
                .map_or_else(|| "—".to_string(), |value| format!("{value:.2} {length}"));
            let spine_head = spines
                .as_ref()
                .and_then(grana_object::SpineAnalysis::mean_head_diameter)
                .map_or_else(|| "—".to_string(), |value| format!("{value:.2} {length}"));
            let spine_neck = spines
                .as_ref()
                .and_then(grana_object::SpineAnalysis::mean_neck_diameter)
                .map_or_else(|| "—".to_string(), |value| format!("{value:.2} {length}"));
            vec![
                (property("Object"), format!("#{}", object_id.raw())),
                (
                    property("Length"),
                    format!("{:.2} {length}", object.length()),
                ),
                (
                    property("Diameter"),
                    format!("{:.2} {length}", object.diameter()),
                ),
                (
                    property("Volume"),
                    format!("{:.2} {volume}", object.volume()),
                ),
                (property("Branches"), object.branches().to_string()),
                (property("Terminals"), object.terminals().to_string()),
                (property("Junctions"), object.junctions().to_string()),
                (property("Nodes"), object.nodes().to_string()),
                (
                    property("Branch depth"),
                    branching.map_or_else(|| "—".to_string(), |held| held.depth().to_string()),
                ),
                (
                    property("Strahler"),
                    branching.map_or_else(|| "—".to_string(), |held| held.strahler().to_string()),
                ),
                (property("Spines"), spine_count),
                (property("Spine density"), spine_density),
                (property("Spine length"), spine_length),
                (property("Spine head diameter"), spine_head),
                (property("Spine neck diameter"), spine_neck),
                (
                    property("Centroid"),
                    format!(
                        "{:.2}, {:.2}, {:.2} {length}",
                        centroid[0], centroid[1], centroid[2]
                    ),
                ),
                (
                    property("Extent"),
                    format!("{:.2} × {:.2} × {:.2} {length}", size[0], size[1], size[2]),
                ),
                (property("Intensity"), intensity_text(intensity)),
            ]
        }
    };
    for (label, value) in rows {
        children.push(view::labelled(ctx, &label, &value));
    }
    if let Some(sholl) = sholl {
        children.push(sholl_chart(ctx, state, &sholl));
    }
    if let Some(analysis) = spines
        && !analysis.spines().is_empty()
    {
        children.push(view::labelled(
            ctx,
            &property("Spine types"),
            &grana_object::SpineKind::ALL
                .into_iter()
                .map(|kind| format!("{} {}", analysis.count_of(kind), kind.label()))
                .collect::<Vec<_>>()
                .join(" · "),
        ));
    }
    if matches!(frame.as_ref(), ObjectFrame::Filaments(_)) {
        children.push(
            view::button_with(
                ctx,
                grana_i18n::object::export_sholl(language),
                Role::SurfaceHigh,
                Length::Fill,
            )
            .press(Message::Command(Command::ExportSholl(id))),
        );
    }
    children.push(
        view::button_with(
            ctx,
            grana_i18n::object::delete_object(language),
            Role::Error,
            Length::Fill,
        )
        .press(Message::Command(Command::DeleteObject {
            set: id,
            time,
            object: object_id,
        })),
    );
    children
}

fn sholl_chart<'a>(
    ctx: &mut BuildContext<'_, Message>,
    state: &'a View<'a>,
    sholl: &grana_object::Sholl,
) -> Element<'a, Message> {
    let language = ctx.language();
    let unit = grana_measure::Unit::length(state.scene.space()).suffix();
    let style = grana_chart::DistributionStyle::Box;
    let heading = grana_chart::Heading::new(
        grana_i18n::object::sholl(language).to_string(),
        grana_i18n::object::sholl_intersections(language).to_string(),
        grana_i18n::object::sholl_radius(language, unit),
    )
    .with_language(language);
    let points = sholl
        .radii()
        .iter()
        .zip(sholl.intersections())
        .map(|(radius, count)| grana_chart::CurvePoint {
            x: *radius,
            value: *count as f32,
            lower: *count as f32,
            upper: *count as f32,
        })
        .collect::<Vec<_>>();
    let reach = sholl.radii().last().copied().unwrap_or(1.0).max(1.0e-3);
    let peak = sholl.peak().map_or(1, |(_, count)| count).max(1) as f32;
    let page = grana_chart::Page::Series(Box::new(grana_chart::SeriesPage {
        heading,
        chart: grana_chart::SeriesChart {
            x: grana_chart::Axis::new(0.0, reach, 5),
            y: grana_chart::Axis::new(0.0, peak, 4),
            curves: vec![grana_chart::Curve::new(String::new(), points)],
            bands: Vec::new(),
            notes: Vec::new(),
            outside: Vec::new(),
        },
        style,
    }));
    let theme = *ctx.theme();
    let style = grana_chart::Style::card(&theme, style).with_language(language);
    let digest = sholl.radii().iter().fold(0u64, |hash, radius| {
        hash.rotate_left(9) ^ u64::from(radius.to_bits())
    });
    let digest = sholl.intersections().iter().fold(digest, |hash, count| {
        hash.rotate_left(7) ^ u64::from(*count)
    });
    grana_ui::canvas(Length::Fill, 148.0).view(digest, move |_, painter, info| {
        page.paint(painter, info.rect, &style, &grana_chart::Decor::default());
    })
}

pub(super) fn spine_kind_name(language: Language, kind: grana_object::SpineKind) -> &'static str {
    match kind {
        grana_object::SpineKind::Stubby => grana_i18n::object::spine_stubby(language),
        grana_object::SpineKind::Thin => grana_i18n::object::spine_thin(language),
        grana_object::SpineKind::Mushroom => grana_i18n::object::spine_mushroom(language),
        grana_object::SpineKind::Filopodium => grana_i18n::object::spine_filopodium(language),
    }
}

pub(super) fn intensity_text(intensity: Option<grana_object::SampleStatistics>) -> String {
    let Some(intensity) = intensity else {
        return "—".to_string();
    };
    format!(
        "{:.0} ± {:.0} ({:.0}–{:.0})",
        intensity.mean(),
        intensity.deviation(),
        intensity.minimum(),
        intensity.maximum(),
    )
}
