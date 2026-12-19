use super::*;

pub(super) fn classifier<'a>(
    ctx: &mut BuildContext<'_, Message>,
    state: &'a View<'a>,
    id: ObjectSetId,
    width: f32,
) -> Vec<Element<'a, Message>> {
    let Some(set) = state.scene.objects.get(id) else {
        return Vec::new();
    };
    let columns = state.scene.classifier_columns(id).unwrap_or_default();
    if columns.is_empty() {
        return Vec::new();
    }
    let language = ctx.language();
    let salt = format!("object.{}.classifier", id.raw());
    let features_key = format!("{salt}.features");
    let key = Key::new(&salt);
    let open = state.workspace.disclosures.is_open(key);
    let features = state
        .workspace
        .classifier_features(state.scene, set)
        .into_iter()
        .filter(|key| columns.iter().any(|column| column.key() == key))
        .collect::<Vec<_>>();
    let current = set.classifier();
    let mut selected = state
        .scene
        .selections()
        .iter()
        .filter(|selection| selection.set == id)
        .filter_map(|selection| match selection.item {
            Item::Object(object) => Some(object),
            Item::Track(_) => None,
        })
        .collect::<Vec<_>>();
    selected.sort_unstable();
    selected.dedup();
    let gated = state.measure.set() == Some(id)
        && state.measure.group() == Group::Object
        && (!state.measure.filters().is_empty() || state.measure.lasso().is_some());
    let mut children = Vec::new();
    if open {
        if let Some(classifier) = current {
            let mut caption = grana_i18n::object::classifier_fit(
                language,
                classifier.features().len(),
                classifier.classes().len(),
                classifier.samples(),
                classifier.accuracy() * 100.0,
            );
            if !classifier.corrections().is_empty() {
                caption.push_str(&format!(
                    " · {}",
                    grana_i18n::object::classifier_corrections(
                        language,
                        classifier.corrections().len()
                    )
                ));
            }
            children.push(view::caption(ctx, &caption));
        }
        children.push(
            view::button_with(
                ctx,
                &grana_i18n::object::measurements(language, features.len()),
                Role::SurfaceHigh,
                Length::Fill,
            )
            .named(&features_key)
            .press(Message::Noop),
        );
        children.push(classifier_menu(ctx, id, &columns, &features, width));
        if gated {
            children.push(view::weak(
                ctx,
                &grana_i18n::object::gate_rows(
                    language,
                    state.measure.rows().len(),
                    state.measure.total(),
                ),
            ));
        }
        if let Some(classifier) = current {
            if !selected.is_empty() && classifier.classes().len() >= 2 {
                let current_codes = selected
                    .iter()
                    .map(|object| classifier.correction(*object))
                    .collect::<Vec<_>>();
                let active = current_codes
                    .first()
                    .copied()
                    .flatten()
                    .filter(|code| current_codes.iter().all(|held| *held == Some(*code)));
                let mut buttons = Vec::with_capacity(classifier.classes().len());
                for (index, name) in classifier.classes().iter().enumerate() {
                    let code = index as u32;
                    let role = if active == Some(code) {
                        Role::Tonal
                    } else {
                        Role::SurfaceHigh
                    };
                    buttons.push(
                        view::button_with(ctx, name, role, Length::Fill)
                            .named(&format!("{salt}.correct.{index}"))
                            .press(Message::Command(Command::CorrectClassifierObjects {
                                set: id,
                                objects: selected.clone(),
                                class: Some(code),
                            })),
                    );
                }
                children.push(
                    ctx.button_group_grid(2, buttons)
                        .named(&format!("{salt}.correct")),
                );
                if selected
                    .iter()
                    .any(|object| classifier.correction(*object).is_some())
                {
                    children.push(
                        view::button_with(
                            ctx,
                            grana_i18n::object::clear_correction(language),
                            Role::SurfaceHigh,
                            Length::Fill,
                        )
                        .named(&format!("{salt}.clear.correction"))
                        .press(Message::Command(
                            Command::CorrectClassifierObjects {
                                set: id,
                                objects: selected.clone(),
                                class: None,
                            },
                        )),
                    );
                }
            }
            children.push(
                view::button_with(
                    ctx,
                    grana_i18n::object::sample_uncertain(language),
                    Role::SurfaceHigh,
                    Length::Fill,
                )
                .named(&format!("{salt}.uncertain"))
                .press(Message::Command(Command::SampleUncertainObjects {
                    set: id,
                })),
            );
            if !classifier.corrections().is_empty() {
                children.push(
                    view::button_with(
                        ctx,
                        grana_i18n::object::incremental_retrain(language),
                        Role::Filled,
                        Length::Fill,
                    )
                    .named(&format!("{salt}.refine"))
                    .press(Message::Command(Command::RefineClassifier { set: id })),
                );
            }
        }
        let label = if current.is_some() {
            grana_i18n::object::retrain_classifier(language)
        } else {
            grana_i18n::object::train_classifier(language)
        };
        children.push(
            view::button_with(ctx, label, Role::PrimaryContainer, Length::Fill).press(
                Message::Command(Command::TrainClassifier {
                    set: id,
                    features: features.clone(),
                }),
            ),
        );
        if let Some(column) = set.manual_label_column()
            && column.categories().is_some_and(|names| names.len() >= 2)
        {
            let label = if current.is_some() {
                grana_i18n::object::retrain_labelled_classifier(language)
            } else {
                grana_i18n::object::train_labelled_classifier(language)
            };
            children.push(
                view::button_with(ctx, label, Role::Filled, Length::Fill).press(Message::Command(
                    Command::TrainLabelledClassifier {
                        set: id,
                        features: features.clone(),
                    },
                )),
            );
        }
        let import = view::button_with(
            ctx,
            grana_i18n::object::import_classifier_preset(language),
            Role::SurfaceHigh,
            Length::Fill,
        )
        .named(&format!("{salt}.import"))
        .press(Message::Command(Command::ImportClassifierPreset {
            set: id,
        }));
        if current.is_some() {
            let export = view::button_with(
                ctx,
                grana_i18n::object::export_classifier_preset(language),
                Role::SurfaceHigh,
                Length::Fill,
            )
            .named(&format!("{salt}.export"))
            .press(Message::Command(Command::ExportClassifierPreset {
                set: id,
            }));
            children.push(ctx.button_group([import, export]));
        } else {
            children.push(import);
        }
        if current.is_some() {
            children.push(
                view::button_with(
                    ctx,
                    grana_i18n::object::clear_classifier(language),
                    Role::Error,
                    Length::Fill,
                )
                .press(Message::Command(Command::ClearClassifier(id))),
            );
        }
    }
    vec![crate::inspector::disclosure(
        ctx,
        &salt,
        grana_i18n::object::classifier(language),
        open,
        children,
    )]
}

pub(super) fn classifier_menu<'a>(
    ctx: &mut BuildContext<'_, Message>,
    id: ObjectSetId,
    columns: &[grana_scene::ClassifierColumn],
    selected: &[String],
    width: f32,
) -> Element<'a, Message> {
    let theme = *ctx.theme();
    let key = format!("object.{}.classifier.features", id.raw());
    let mut rows = Vec::with_capacity(columns.len());
    for (index, column) in columns.iter().enumerate() {
        let chosen = selected.iter().any(|key| key == column.key());
        let next = columns
            .iter()
            .filter(|candidate| {
                if candidate.key() == column.key() {
                    !chosen
                } else {
                    selected.iter().any(|key| key == candidate.key())
                }
            })
            .map(|candidate| candidate.key().to_string())
            .collect::<Vec<_>>();
        rows.push(
            grana_ui::widget::menu_row(&theme, column.label(), chosen)
                .key(Key::index(&key, index))
                .press(Message::SetClassifierFeatures {
                    set: id,
                    features: next,
                }),
        );
    }
    let content = rows.len() as f32 * 32.0 + 16.0;
    let list = grana_ui::widget::scroll_list(
        Key::new(format!("{key}.list")),
        Length::Fixed(content.min(240.0)),
        Some(content),
        0.0,
        rows,
    );
    grana_ui::popover::popup(Key::new(&key), width.max(200.0), [list])
}
