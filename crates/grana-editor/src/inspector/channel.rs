use super::*;

const HEIGHT: f32 = 38.0;
const INSET: f32 = 8.0;

pub(super) fn channels<'a>(
    ctx: &mut BuildContext<'_, Message>,
    state: &'a View<'a>,
) -> Element<'a, Message> {
    let scene = state.scene;
    let count = scene.channels.len();
    let enabled = scene
        .channels
        .iter()
        .filter(|channel| channel.enabled)
        .count();
    let language = ctx.language();
    let header = view::section_header(
        ctx,
        grana_i18n::inspector::channels(language),
        Some(&format!("{enabled:02} / {count:02}")),
    );
    let header = if state.access.author() && scene.base_channels() >= 2 {
        let unmix = view::button_with(
            ctx,
            grana_i18n::inspector::unmix(language),
            Role::Outlined,
            Length::Auto,
        )
        .named("channels.unmix")
        .press(Message::BeginUnmix);
        grana_ui::row()
            .align(Align::Center)
            .gap(12.0)
            .children([header, unmix])
    } else {
        header
    };
    let mut rows = vec![header];
    rows.extend((0..count).map(|index| channel_row(ctx, state, index)));
    grana_ui::column().gap(3.0).children(rows)
}

fn channel_row<'a>(
    ctx: &mut BuildContext<'_, Message>,
    state: &'a View<'a>,
    index: usize,
) -> Element<'a, Message> {
    let theme = *ctx.theme();
    let p = theme.palette;
    let source = state.scene.channel(index);
    let channel = &state.scene.channels[index];
    let active = state.scene.selected == index;
    let enabled = channel.enabled;
    let tint = Color::from_rgb_f32(channel.tint());
    let ink = if enabled { p.on_surface() } else { p.outline() };
    let mono = theme.font(Level::Monospace);
    let font = theme.font(if active { Level::Title } else { Level::Body });
    let corners = Corners::all(theme.metrics.corner_sm());
    let histogram = source.histogram().filter(|_| !source.indexed());
    let data = source.intensity();
    let window = channel.window;
    let pick = grana_ui::canvas(Length::Fill, HEIGHT)
        .view(
            (
                index,
                source.name(),
                tint,
                active,
                enabled,
                channel.opacity.to_bits(),
                histogram.map(|h| h.digest()),
                data.min().to_bits(),
                data.max().to_bits(),
                window.min().to_bits(),
                window.max().to_bits(),
            ),
            move |_, painter, info| {
                let r = info.rect;
                let mid = r.center().y;
                let left = r.min.x;
                let right = r.max.x;
                painter.rect(
                    r,
                    corners,
                    p.on_surface()
                        .with_alpha(0.055 * info.hover + 0.06 * info.press),
                );
                let stripe = Rect::from_center_size(
                    Vec2::new(left + 3.0, mid),
                    Vec2::new(
                        if active { 4.0 } else { 2.0 },
                        if active { 26.0 } else { 16.0 },
                    ),
                );
                painter.rect(
                    stripe,
                    Corners::all(1.0),
                    tint.with_alpha(if enabled { 1.0 } else { 0.32 }),
                );
                let column = |x: f32, end: f32| {
                    Rect::from_min_max(Vec2::new(x, r.min.y), Vec2::new(end, r.max.y))
                };
                let id = format!("{:02}", index + 1);
                let number =
                    TextStyle::new(mono, if active { p.on_surface() } else { p.outline() });
                let label_x = left + 20.0 + painter.measure(&id, number).x;
                painter.text_in(column(left + 11.0, label_x), &id, number, Align::Center);
                let mut label_end = right - 46.0;
                if let Some(histogram) = histogram
                    && data.span() > 0.0
                {
                    let plot = Rect::from_center_size(
                        Vec2::new(label_end - 31.0, mid),
                        Vec2::new(62.0, 22.0),
                    );
                    let profile = grana_ui::HistogramProfile::new(histogram.profiled(data, 32));
                    let fraction = |value: f32| (value - data.min()) / data.span();
                    profile.paint(
                        painter,
                        plot,
                        fraction(window.min())..=fraction(window.max()),
                        tint.with_alpha(if enabled { 0.94 } else { 0.36 }),
                        p.outline_variant(),
                    );
                    label_end = plot.min.x - 6.0;
                }
                painter.text_in(
                    column(label_x, label_end),
                    source.name(),
                    TextStyle::new(font, ink).truncating(),
                    Align::Center,
                );
                painter.text_in(
                    column(right - 44.0, right - 3.0),
                    &format!("{:.0}%", channel.opacity * 100.0),
                    TextStyle::new(mono, ink).aligned(Align::End),
                    Align::Center,
                );
            },
        )
        .key(Key::index("channel.pick", index))
        .focus_ring(corners)
        .tooltip(source.name())
        .press(Message::Command(Command::SelectChannel(index)));
    let switch = grana_ui::widget::toggle(&theme, enabled)
        .key(Key::index("channel.enabled", index))
        .on_toggle(move |enabled| {
            Message::Command(Command::SetChannelEnabled {
                channel: index,
                enabled,
            })
        });
    let background = if active {
        Role::CardElevated
    } else {
        Role::Card
    };
    grana_ui::row()
        .width(Length::Fill)
        .height(Length::Fixed(HEIGHT))
        .align(Align::Center)
        .background(
            theme
                .surface(background, grana_ui::State::Rest)
                .with_corners(corners),
        )
        .padding(Edges {
            right: INSET,
            ..Edges::ZERO
        })
        .gap(5.0)
        .children([pick, switch])
}
