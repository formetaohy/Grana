use super::*;

use grana_scene::PixelClassifierSpec;

pub(super) fn pixel_classifier_fields<'a>(
    ctx: &mut BuildContext<'_, Message>,
    state: &'a View<'a>,
    channel: usize,
    classifier: &PixelClassifierSpec,
    width: f32,
) -> Vec<Element<'a, Message>> {
    let language = ctx.language();
    let scene = state.scene;
    let mut children = Vec::new();
    let status = match classifier.model() {
        Some(model) => grana_i18n::pixel::fit(
            language,
            classifier.feature_count(),
            model.weights().len(),
            model.samples(),
            model.accuracy() * 100.0,
        ),
        None => grana_i18n::pixel::untrained(language).to_string(),
    };
    let corrections = classifier
        .strokes()
        .iter()
        .filter(|stroke| stroke.is_correction())
        .count();
    let mut caption = format!(
        "{status} · {}",
        grana_i18n::pixel::strokes(language, classifier.strokes().len())
    );
    if corrections > 0 {
        caption.push_str(&format!(
            " · {}",
            grana_i18n::pixel::corrections(language, corrections)
        ));
    }
    children.push(view::caption(ctx, &caption));
    if !state.access.author() {
        return children;
    }
    let classes = classifier
        .classes()
        .iter()
        .enumerate()
        .map(|(index, name)| (index, name.clone()))
        .collect::<Vec<_>>();
    children.push(crate::inspector::form_combo(
        ctx,
        &format!("pixel.{channel}.target"),
        grana_i18n::pixel::output_class(language),
        &classes,
        Some(classifier.target()),
        width - crate::panel::FORM_LABEL,
        move |target| Message::Command(Command::SetPixelTarget { channel, target }),
    ));
    let (output_label, output_role, next_output) = match classifier.output() {
        grana_scene::PixelOutput::Target => (
            grana_i18n::pixel::show_uncertainty(language),
            Role::SurfaceHigh,
            grana_scene::PixelOutput::Uncertainty,
        ),
        grana_scene::PixelOutput::Uncertainty => (
            grana_i18n::pixel::show_target(language),
            Role::Tonal,
            grana_scene::PixelOutput::Target,
        ),
    };
    children.push(
        view::button_with(ctx, output_label, output_role, Length::Fill)
            .named(&format!("pixel.{channel}.output"))
            .press(Message::Command(Command::SetPixelOutput {
                channel,
                output: next_output,
            })),
    );
    let theme = *ctx.theme();
    let field_style = TextStyle::new(theme.font(Level::Body), theme.palette.on_surface());
    let name = state
        .workspace
        .pixel_class_name
        .get(&channel)
        .map(String::as_str)
        .unwrap_or("");
    let field_width = (width - 112.0).max(120.0);
    let field = grana_ui::widget::text_field(name, field_style, field_width, false)
        .key(Key::new(format!("pixel.{channel}.class.name")))
        .on_commit(move |text: &str| Message::SetPixelClassName {
            channel,
            text: text.to_string(),
        });
    let add = view::button(
        ctx,
        grana_i18n::pixel::add_class(language),
        Role::SurfaceHigh,
    )
    .named(&format!("pixel.{channel}.class.add"))
    .enabled(!name.trim().is_empty())
    .press(Message::AddPixelClass { channel });
    children.push(
        grana_ui::row()
            .gap(6.0)
            .align(Align::Center)
            .children([field, add]),
    );
    let features_key = format!("pixel.{channel}.features");
    let current = classifier.channels();
    let names = scene
        .dataset
        .channels()
        .iter()
        .map(|info| info.name().to_string())
        .collect::<Vec<_>>();
    let chosen = current
        .iter()
        .filter_map(|channel| names.get(*channel))
        .map(String::as_str)
        .collect::<Vec<_>>()
        .join(", ");
    children.push(
        view::button_with(
            ctx,
            &format!("{}: {chosen}", grana_i18n::pixel::features(language)),
            Role::SurfaceHigh,
            Length::Fill,
        )
        .named(&features_key)
        .press(Message::Noop),
    );
    let mut rows = Vec::new();
    for (candidate, info) in scene.dataset.channels().iter().enumerate() {
        if candidate >= channel || info.indexed() || info.intensity().span() <= 0.0 {
            continue;
        }
        let present = current.contains(&candidate);
        let mut next = current.to_vec();
        if present {
            next.retain(|held| *held != candidate);
        } else {
            next.push(candidate);
        }
        let message =
            (!next.is_empty()).then_some(Message::Command(Command::SetPixelClassifierChannels {
                channel,
                channels: next,
            }));
        rows.push(view::menu_row(
            ctx,
            &format!("{features_key}.{candidate}"),
            info.name(),
            present,
            message,
        ));
    }
    children.push(view::menu(
        ctx,
        Key::new(&features_key),
        width.max(220.0),
        rows,
    ));
    let default_sigma = scene.dataset.voxel_size().min_element().max(0.05);
    let smoothing = match classifier.sigma() {
        Some(sigma) => grana_i18n::pixel::smoothing_value(
            language,
            sigma,
            grana_measure::Unit::length(scene.space()).suffix(),
        ),
        None => grana_i18n::pixel::smoothing_off(language).to_string(),
    };
    let next_sigma = if classifier.sigma().is_some() {
        None
    } else {
        Some(default_sigma)
    };
    children.push(
        view::button_with(
            ctx,
            &format!("{}: {smoothing}", grana_i18n::pixel::smoothing(language)),
            Role::SurfaceHigh,
            Length::Fill,
        )
        .named(&format!("pixel.{channel}.smoothing"))
        .press(Message::Command(Command::SetPixelClassifierSigma {
            channel,
            sigma: next_sigma,
        })),
    );
    children.push(
        view::button_with(
            ctx,
            grana_i18n::pixel::annotate(language),
            Role::PrimaryContainer,
            Length::Fill,
        )
        .named(&format!("pixel.{channel}.annotate"))
        .press(Message::ArmPixel { channel }),
    );
    let trained = classifier.model().is_some();
    let label = if trained {
        grana_i18n::pixel::retrain(language)
    } else {
        grana_i18n::pixel::train(language)
    };
    children.push(
        view::button_with(ctx, label, Role::Filled, Length::Fill)
            .named(&format!("pixel.{channel}.train"))
            .press(Message::Command(Command::TrainPixelClassifier {
                channel,
                fresh: false,
            })),
    );
    if trained {
        children.push(
            view::button_with(
                ctx,
                grana_i18n::pixel::fresh_retrain(language),
                Role::SurfaceHigh,
                Length::Fill,
            )
            .named(&format!("pixel.{channel}.fresh"))
            .press(Message::Command(Command::TrainPixelClassifier {
                channel,
                fresh: true,
            })),
        );
    }
    let import = view::button_with(
        ctx,
        grana_i18n::pixel::import(language),
        Role::SurfaceHigh,
        Length::Fill,
    )
    .named(&format!("pixel.{channel}.import"))
    .press(Message::Command(Command::ImportPixelClassifier { channel }));
    let export = view::button_with(
        ctx,
        grana_i18n::pixel::export(language),
        Role::SurfaceHigh,
        Length::Fill,
    )
    .named(&format!("pixel.{channel}.export"))
    .press(Message::Command(Command::ExportPixelClassifier { channel }));
    children.push(ctx.button_group([import, export]));
    if !classifier.strokes().is_empty() {
        children.push(
            view::button_with(
                ctx,
                grana_i18n::pixel::clear_strokes(language),
                Role::Error,
                Length::Fill,
            )
            .named(&format!("pixel.{channel}.clear"))
            .press(Message::Command(Command::ClearPixelStrokes { channel })),
        );
    }
    children
}
