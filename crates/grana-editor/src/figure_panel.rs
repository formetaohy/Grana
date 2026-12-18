use glam::Vec2;
use grana_session::Command;
use grana_ui::{
    Align, Border, BuildContext, Color, Corners, Edges, Element, Fill, Icon, Key, Length, Level,
    Painter, Rect, Role, TextStyle, TypeStyle,
};

use crate::message::Message;
use crate::state::View;
use crate::view;

const LEFT_WIDTH: f32 = 400.0;
const PANEL_PAD: f32 = 12.0;

pub(crate) fn view<'a>(
    ctx: &mut BuildContext<'_, Message>,
    state: &'a View<'a>,
    width: f32,
) -> Element<'a, Message> {
    let language = ctx.language();
    let authoring = state.access.author();
    let figure = state.figure;
    let left_width = LEFT_WIDTH.min((width - 24.0).max(240.0));
    let field_width = (left_width - PANEL_PAD * 2.0 - 24.0).max(120.0);
    let theme = *ctx.theme();
    let field_style = TextStyle::new(theme.font(Level::Body), theme.palette.on_surface());
    let mut left = Vec::new();

    let mut settings = vec![
        view::card_title(
            ctx,
            Icon::Grid,
            grana_i18n::panel::figure(language),
            Some(&grana_i18n::board::panel_count(
                language,
                figure.panels.len(),
            )),
        ),
        grana_ui::widget::text_field(&figure.title, field_style, field_width, false)
            .key(Key::new("figure.title"))
            .named("figure.title")
            .enabled(authoring)
            .on_commit(|text: &str| Message::FigureSetTitle(text.to_string())),
    ];
    let column_buttons = grana_board::MAX_COLUMNS as usize;
    let mut columns = Vec::with_capacity(column_buttons);
    for cols in 1..=column_buttons {
        let active = usize::from(figure.columns) == cols;
        let role = if active {
            Role::Tonal
        } else {
            Role::SurfaceHigh
        };
        columns.push(
            view::button_with(ctx, &cols.to_string(), role, Length::Fill)
                .named(&format!("figure.columns.{cols}"))
                .enabled(authoring)
                .press(Message::FigureSetColumns(cols)),
        );
    }
    settings.push(view::form_row(
        ctx,
        grana_i18n::board::columns(language),
        ctx.button_group(columns),
    ));
    let scale_toggle = ctx
        .toggle_row(grana_i18n::board::scale_bar(language), figure.scale.enabled)
        .named("figure.scale")
        .on_toggle(Message::FigureSetScaleEnabled);
    settings.push(if authoring {
        scale_toggle
    } else {
        scale_toggle.enabled(false)
    });
    let length_text = figure
        .scale
        .length
        .map(crate::state::voxel_text)
        .unwrap_or_default();
    let current_length = figure.scale.length;
    let length_field = grana_ui::widget::text_field(&length_text, field_style, 150.0, false)
        .key(Key::new("figure.scale.length"))
        .named("figure.scale.length")
        .enabled(authoring)
        .on_commit(move |text: &str| {
            let trimmed = text.trim();
            let value = if trimmed.is_empty() {
                None
            } else {
                match trimmed.parse::<f32>() {
                    Ok(value) if value.is_finite() && value > 0.0 && value <= 1.0e7 => Some(value),
                    _ => current_length,
                }
            };
            Message::FigureSetScaleLength(value)
        });
    let length_row = grana_ui::row().gap(8.0).align(Align::Center).children([
        length_field,
        if figure.scale.length.is_none() {
            view::weak(ctx, grana_i18n::board::scale_auto(language))
        } else {
            grana_ui::spacer(0.0)
        },
    ]);
    settings.push(view::form_row(
        ctx,
        grana_i18n::board::scale_length(language),
        length_row,
    ));
    let legend_toggle = ctx
        .toggle_row(
            grana_i18n::board::legend_toggle(language),
            figure.legend.enabled,
        )
        .named("figure.legend")
        .on_toggle(Message::FigureSetLegendEnabled);
    settings.push(if authoring {
        legend_toggle
    } else {
        legend_toggle.enabled(false)
    });
    let export_ready = !figure.panels.is_empty();
    let mut exports = Vec::with_capacity(3);
    for (index, format) in grana_board::Format::ALL.into_iter().enumerate() {
        let label = match format {
            grana_board::Format::Png => grana_i18n::board::export_png(language),
            grana_board::Format::Svg => grana_i18n::board::export_svg(language),
            grana_board::Format::Pdf => grana_i18n::board::export_pdf(language),
        };
        let role = if index == 0 {
            Role::Filled
        } else {
            Role::Tonal
        };
        exports.push(
            view::button_with(ctx, label, role, Length::Fill)
                .named(&format!("figure.export.{}", format.extension()))
                .enabled(export_ready)
                .press(Message::Command(Command::SaveFigurePlate(format))),
        );
    }
    settings.push(ctx.button_group(exports).named("figure.exports"));
    left.push(view::card(ctx, 8.0, settings));

    let mut add = vec![view::card_title(
        ctx,
        Icon::Plus,
        grana_i18n::board::add_panel(language),
        None,
    )];
    let full = figure.panels.len() >= grana_board::MAX_PANELS;
    let can_add = authoring && !full;
    let kinds = [
        (
            grana_i18n::board::add_plot(language),
            Message::FigureAddPlot,
            "figure.add.plot",
        ),
        (
            grana_i18n::board::add_comparison(language),
            Message::FigureAddComparison,
            "figure.add.comparison",
        ),
        (
            grana_i18n::board::add_note(language),
            Message::FigureAddNote,
            "figure.add.note",
        ),
    ];
    let mut kind_buttons = Vec::with_capacity(kinds.len());
    for (label, message, key) in kinds {
        kind_buttons.push(
            view::button_with(ctx, label, Role::SurfaceHigh, Length::Fill)
                .named(key)
                .enabled(can_add)
                .press(message),
        );
    }
    add.push(ctx.button_group(kind_buttons));
    if state.views.is_empty() {
        add.push(view::weak(ctx, grana_i18n::board::no_views(language)));
    } else {
        let mut view_buttons = Vec::with_capacity(state.views.len());
        for (index, named) in state.views.iter().enumerate() {
            let name = named.name.clone();
            view_buttons.push(
                view::button_with(ctx, &name, Role::SurfaceHigh, Length::Fill)
                    .named(&format!("figure.add.view.{index}"))
                    .enabled(can_add)
                    .press(Message::FigureAddView(name)),
            );
        }
        add.push(ctx.button_group_grid(2, view_buttons));
    }
    left.push(view::card(ctx, 8.0, add));

    if figure.panels.is_empty() {
        let empty_title = view::card_title(
            ctx,
            Icon::Layers,
            grana_i18n::board::panels(language),
            Some("0"),
        );
        let empty_hint = view::weak(ctx, grana_i18n::board::empty(language));
        left.push(view::card(ctx, 8.0, vec![empty_title, empty_hint]));
    } else {
        let mut list = vec![view::card_title(
            ctx,
            Icon::Layers,
            grana_i18n::board::panels(language),
            Some(&grana_i18n::board::panel_count(
                language,
                figure.panels.len(),
            )),
        )];
        let total = figure.panels.len();
        for (index, panel) in figure.panels.iter().enumerate() {
            let letter = grana_board::panel_letter(index);
            let kind = match &panel.kind {
                grana_board::PanelKind::View { .. } => grana_i18n::board::kind_view(language),
                grana_board::PanelKind::Plot => grana_i18n::board::kind_plot(language),
                grana_board::PanelKind::Comparison { .. } => {
                    grana_i18n::board::kind_comparison(language)
                }
                grana_board::PanelKind::Note { .. } => grana_i18n::board::kind_note(language),
            };
            let header = grana_ui::row()
                .width(Length::Fill)
                .gap(6.0)
                .align(Align::Center)
                .children([
                    ctx.caption(&format!("{letter} · {kind}"))
                        .width(Length::Fill),
                    view::icon_button(
                        ctx,
                        &format!("figure.panel.{index}.up"),
                        Icon::ChevronUp,
                        28.0,
                        Role::Standard,
                        grana_i18n::board::move_up(language),
                        Message::FigureMovePanel { index, up: true },
                    )
                    .enabled(authoring && index > 0),
                    view::icon_button(
                        ctx,
                        &format!("figure.panel.{index}.down"),
                        Icon::ChevronDown,
                        28.0,
                        Role::Standard,
                        grana_i18n::board::move_down(language),
                        Message::FigureMovePanel { index, up: false },
                    )
                    .enabled(authoring && index + 1 < total),
                    view::icon_button(
                        ctx,
                        &format!("figure.panel.{index}.remove"),
                        Icon::Trash,
                        28.0,
                        Role::Standard,
                        grana_i18n::board::remove(language),
                        Message::FigureRemovePanel(index),
                    )
                    .enabled(authoring),
                ]);
            let inner_width = (field_width - 16.0).max(120.0);
            let title_field =
                grana_ui::widget::text_field(&panel.title, field_style, inner_width, false)
                    .key(Key::index("figure.panel.title", index))
                    .named(&format!("figure.panel.{index}.title"))
                    .enabled(authoring)
                    .on_commit(move |text: &str| Message::FigureSetPanelTitle {
                        index,
                        title: text.to_string(),
                    });
            let mut rows = vec![header, title_field];
            if let grana_board::PanelKind::Note { text } = &panel.kind {
                let note = grana_ui::widget::text_field(text, field_style, inner_width, true)
                    .key(Key::index("figure.panel.note", index))
                    .named(&format!("figure.panel.{index}.note"))
                    .enabled(authoring)
                    .on_commit(move |text: &str| Message::FigureSetPanelNote {
                        index,
                        text: text.to_string(),
                    });
                rows.push(note);
            }
            list.push(
                ctx.card(Role::CardElevated, Edges::all(10.0), 6.0, rows)
                    .named(&format!("figure.panel.{index}")),
            );
        }
        left.push(view::card(ctx, 8.0, list));
    }

    let mut left_column = grana_ui::column()
        .width(Length::Fixed(left_width))
        .gap(10.0)
        .children(left);
    left_column = left_column.named("figure.editor");

    let preview_height = (ctx.theme().metrics.control_height() * 12.0).max(380.0);
    let preview_figure = figure.clone();
    let preview_language = language;
    let palette = theme.palette;
    let preview = grana_ui::canvas(Length::Fill, preview_height)
        .named("figure.preview")
        .view(
            (preview_figure.document(), preview_language),
            move |_, painter, info| {
                paint_preview(
                    painter,
                    info.rect,
                    &preview_figure,
                    preview_language,
                    palette,
                );
            },
        );
    let preview_title = view::card_title(
        ctx,
        Icon::Camera,
        grana_i18n::board::preview(preview_language),
        None,
    );
    let right = view::card(ctx, 8.0, vec![preview_title, preview]).width(Length::Fill);
    grana_ui::row()
        .width(Length::Fill)
        .gap(12.0)
        .align(Align::Start)
        .children([left_column, right])
}

fn paint_preview(
    painter: &mut Painter,
    rect: Rect,
    figure: &grana_board::Figure,
    language: grana_i18n::Language,
    palette: grana_ui::Palette,
) {
    painter.rect(rect, Corners::all(10.0), palette.surface_container_low());
    if figure.panels.is_empty() {
        painter.text_in(
            rect,
            grana_i18n::board::empty(language),
            TextStyle::new(
                TypeStyle::new(12.5, 400.0, 18.0),
                palette.on_surface_variant(),
            )
            .aligned(Align::Center)
            .wrapping(),
            Align::Center,
        );
        return;
    }
    let placeholder = [grana_board::LegendItem {
        title: grana_i18n::board::legend(language).to_string(),
        kind: grana_board::LegendKind::Swatches {
            colors: vec![[0.45, 0.65, 0.95]],
        },
    }];
    let legends: &[grana_board::LegendItem] = if figure.legend.enabled {
        &placeholder
    } else {
        &[]
    };
    let layout = grana_board::layout(figure, legends);
    let inner = rect.shrink(14.0);
    if inner.width() <= 1.0 || inner.height() <= 1.0 {
        return;
    }
    let scale = (inner.width() / layout.size[0] as f32)
        .min(inner.height() / layout.size[1] as f32)
        .max(0.01);
    let width = layout.size[0] as f32 * scale;
    let height = layout.size[1] as f32 * scale;
    let origin = Vec2::new(
        inner.min.x + (inner.width() - width) * 0.5,
        inner.min.y + (inner.height() - height) * 0.5,
    );
    let map = |point: Vec2| origin + point * scale;
    let map_rect = |value: Rect| Rect::from_min_max(map(value.min), map(value.max));
    let page = Rect::from_min_size(origin, Vec2::new(width, height));
    painter.rect(page, Corners::all(6.0), palette.surface_dim());
    if let Some(title) = layout.title {
        let title_rect = map_rect(title);
        painter.text_in(
            title_rect,
            figure.title.trim(),
            TextStyle::new(
                TypeStyle::new((26.0 * scale).clamp(7.0, 16.0), 600.0, 18.0),
                palette.on_surface(),
            )
            .truncating(),
            Align::Center,
        );
    }
    for (index, (slot, panel)) in layout.panels.iter().zip(&figure.panels).enumerate() {
        let body = map_rect(slot.body);
        let (fill, accent) = match &panel.kind {
            grana_board::PanelKind::View { .. } => {
                (palette.surface_container_highest(), palette.primary())
            }
            grana_board::PanelKind::Plot => (palette.primary_container(), palette.primary()),
            grana_board::PanelKind::Comparison { .. } => {
                (palette.surface_container_high(), palette.primary())
            }
            grana_board::PanelKind::Note { .. } => {
                (palette.surface_container(), palette.on_surface_variant())
            }
        };
        painter.outlined(
            body,
            Corners::all(4.0),
            Fill::Solid(fill),
            Border {
                width: 1.0,
                color: accent.with_alpha(0.35),
            },
        );
        if body.width() > 18.0 && body.height() > 14.0 {
            let letter = grana_board::panel_letter(index);
            painter.text_in(
                Rect::from_min_size(body.min + Vec2::new(4.0, 2.0), Vec2::new(16.0, 14.0)),
                &letter,
                TextStyle::new(TypeStyle::new(9.0, 700.0, 12.0), accent),
                Align::Start,
            );
            if matches!(panel.kind, grana_board::PanelKind::View { .. }) && figure.scale.enabled {
                let bar = Rect::from_min_size(
                    Vec2::new(body.min.x + 6.0, body.max.y - 10.0),
                    Vec2::new((body.width() * 0.24).clamp(8.0, 42.0), 2.0),
                );
                painter.rect(bar, Corners::all(1.0), Color::white_alpha(0.85));
            }
        }
        let caption = map_rect(slot.caption);
        if !panel.title.trim().is_empty() && caption.width() > 10.0 {
            painter.text_in(
                caption,
                panel.title.trim(),
                TextStyle::new(
                    TypeStyle::new(9.0, 500.0, 12.0),
                    palette.on_surface_variant(),
                )
                .truncating(),
                Align::Center,
            );
        }
    }
    if let Some(legend) = layout.legend {
        let area = map_rect(legend);
        painter.rect(area, Corners::all(3.0), palette.surface_container());
        painter.text_in(
            area.shrink(4.0),
            grana_i18n::board::legend(language),
            TextStyle::new(
                TypeStyle::new(9.0, 500.0, 12.0),
                palette.on_surface_variant(),
            ),
            Align::Start,
        );
    }
}
