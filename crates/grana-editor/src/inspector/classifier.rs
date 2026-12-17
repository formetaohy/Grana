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
            model.positives(),
            model.negatives(),
            model.accuracy() * 100.0,
        ),
        None => grana_i18n::pixel::untrained(language).to_string(),
    };
    children.push(view::caption(
        ctx,
        &format!(
            "{status} · {}",
            grana_i18n::pixel::strokes(language, classifier.strokes().len())
        ),
    ));
    if !state.access.author() {
        return children;
    }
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
    let label = if classifier.model().is_some() {
        grana_i18n::pixel::retrain(language)
    } else {
        grana_i18n::pixel::train(language)
    };
    children.push(
        view::button_with(ctx, label, Role::Filled, Length::Fill)
            .named(&format!("pixel.{channel}.train"))
            .press(Message::Command(Command::TrainPixelClassifier { channel })),
    );
    let inner = ctx.theme().metrics.corner_xs();
    let gap = ctx.theme().metrics.group_gap();
    let transfer = [
        view::button_shaped(
            ctx,
            grana_i18n::pixel::import(language),
            Role::SurfaceHigh,
            Length::Fill,
            Corners::group_horizontal(0, 2, Corners::CAPSULE, inner, false),
        )
        .named(&format!("pixel.{channel}.import"))
        .press(Message::Command(Command::ImportPixelClassifier { channel })),
        view::button_shaped(
            ctx,
            grana_i18n::pixel::export(language),
            Role::SurfaceHigh,
            Length::Fill,
            Corners::group_horizontal(1, 2, Corners::CAPSULE, inner, false),
        )
        .named(&format!("pixel.{channel}.export"))
        .press(Message::Command(Command::ExportPixelClassifier { channel })),
    ];
    children.push(grana_ui::row().gap(gap).children(transfer));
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
