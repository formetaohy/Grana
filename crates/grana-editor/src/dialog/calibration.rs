use crate::Message;
use crate::View;
use glam::Vec2;
use grana_ui::{
    Align, BuildContext, Color, Edges, Element, Icon, Key, Layer, Length, Level, Rect, Role,
    TextStyle,
};
use grana_volume::CalibrationOrigin;

pub(crate) fn view<'a>(
    ctx: &mut BuildContext<'_, Message>,
    stage: Rect,
    state: &'a View<'a>,
) -> Vec<Element<'a, Message>> {
    const AXES: [&str; 3] = ["X", "Y", "Z"];
    let sheet = state.workspace.calibration.as_ref();
    let open = state.workspace.navigation.dialog == crate::Dialog::Calibration;
    let theme = *ctx.theme();
    let palette = theme.palette;
    let language = ctx.language();
    let authoring = state.access.author();
    let width = (stage.width() - 64.0).clamp(420.0, 560.0);
    let height = 286.0;
    let Some(frame) = crate::dialog::sheet(
        ctx,
        stage,
        Key::new("calibration.dialog"),
        open,
        Vec2::new(width, height),
    ) else {
        return Vec::new();
    };
    let Some(sheet) = sheet else {
        return Vec::new();
    };
    let known = sheet.known();
    let values = sheet
        .fields
        .clone()
        .map(|text| crate::state::voxel_value(&text));
    let valid = values.iter().all(Option::is_some);
    let rect = frame.rect;
    let backdrop = crate::dialog::scrim(
        ctx,
        stage,
        "calibration.scrim",
        open,
        Layer::Popup,
        Some(Message::DismissCalibration),
    );
    let symbol = if known.iter().all(|known| *known) {
        Icon::Ruler
    } else {
        Icon::Warning
    };
    let head = grana_ui::row()
        .width(Length::Fill)
        .align(Align::Center)
        .children([
            crate::view::card_title(
                ctx,
                symbol,
                grana_i18n::inspector::voxel_size(language),
                None,
            )
            .width(Length::Fill),
            crate::view::icon_button(
                ctx,
                "calibration.close",
                Icon::Close,
                28.0,
                Role::SurfaceHigh,
                grana_i18n::common::close(language),
                Message::DismissCalibration,
            ),
        ]);
    let detail = format!(
        "{} · {}×{}×{} · {}",
        sheet.name,
        sheet.extent[0],
        sheet.extent[1],
        sheet.extent[2],
        match sheet.origin {
            CalibrationOrigin::Metadata => grana_i18n::inspector::calibration_metadata(language),
            CalibrationOrigin::Project => grana_i18n::inspector::calibration_project(language),
            CalibrationOrigin::User => grana_i18n::inspector::calibration_user(language),
        }
    );
    let diagram_spacing = [0, 1, 2].map(|axis| values[axis].unwrap_or(sheet.spacing[axis]));
    let hover = sheet.hover;
    let font = theme.font(Level::Caption);
    let diagram = grana_ui::canvas(Length::Fixed(120.0), 120.0)
        .view(
            (diagram_spacing.map(f32::to_bits), known, hover),
            move |_, painter, info| {
                paint_voxel_cell(
                    painter,
                    info.rect,
                    diagram_spacing,
                    known,
                    hover,
                    palette,
                    font,
                );
            },
        )
        .named("calibration.cell");
    let field_width = (width - 40.0 - 120.0 - 16.0 - 16.0) / 3.0;
    let mut fields = Vec::with_capacity(3);
    for (axis, text) in sheet.fields.iter().enumerate() {
        let name = format!("calibration.{}", AXES[axis].to_ascii_lowercase());
        let active = hover == Some(axis);
        let color = if known[axis] {
            palette.on_surface()
        } else {
            palette.warning()
        };
        let style = TextStyle::new(theme.font(Level::Body), color);
        let field = grana_ui::widget::text_field(text, style, field_width, false)
            .key(Key::new(&name))
            .select_all()
            .enabled(authoring)
            .error(values[axis].is_none())
            .on_commit(move |text: &str| Message::SetVoxelField {
                axis,
                text: text.to_string(),
            });
        let known_axis = known[axis];
        let dim = hover.is_some() && !active;
        let ruler = grana_ui::canvas(Length::Fixed(field_width), 8.0).view(
            (known_axis, active, dim),
            move |_, painter, info| {
                paint_provenance(painter, info.rect, known_axis, active, dim, palette);
            },
        );
        let label_style = TextStyle::new(
            font,
            if active {
                palette.on_surface()
            } else if known[axis] {
                palette.on_surface_variant()
            } else {
                palette.warning()
            },
        );
        fields.push(
            grana_ui::column()
                .width(Length::Fixed(field_width))
                .gap(4.0)
                .hit_target()
                .on_hover(move |inside| Message::CalibrationHover { axis, inside })
                .children([
                    grana_ui::canvas(Length::Fill, 16.0).view(
                        (axis, known[axis], active),
                        move |_, painter, info| {
                            painter.text_in(info.rect, AXES[axis], label_style, Align::Center);
                        },
                    ),
                    field,
                    ruler,
                ]),
        );
    }
    let body = grana_ui::row().gap(16.0).align(Align::Center).children([
        diagram,
        grana_ui::row()
            .width(Length::Fill)
            .gap(8.0)
            .children(fields),
    ]);
    let actions = grana_ui::row().gap(8.0).children([
        crate::view::button_with(
            ctx,
            grana_i18n::common::cancel(language),
            Role::SurfaceHigh,
            Length::Fill,
        )
        .named("calibration.dismiss")
        .press(Message::DismissCalibration),
        crate::view::button_with(
            ctx,
            grana_i18n::common::apply(language),
            Role::Filled,
            Length::Fill,
        )
        .named("calibration.apply")
        .press(Message::ApplyCalibration)
        .enabled(valid && authoring),
    ]);
    let sheet_element = grana_ui::column()
        .padding(Edges::all(20.0))
        .gap(14.0)
        .background(frame.surface)
        .clipped()
        .children([head, crate::view::caption(ctx, &detail), body, actions])
        .at(rect)
        .layer(Layer::Popup)
        .blocks_pointer()
        .modal();
    vec![backdrop, sheet_element]
}

fn paint_voxel_cell(
    painter: &mut grana_ui::Painter,
    rect: Rect,
    spacing: [f32; 3],
    known: [bool; 3],
    hover: Option<usize>,
    palette: grana_ui::Palette,
    font: grana_ui::TypeStyle,
) {
    let largest = spacing.iter().copied().fold(0.0f32, f32::max).max(1.0e-6);
    let ratio = spacing.map(|value| (value / largest).clamp(0.05, 1.0));
    let depth = Vec2::new(0.62, -0.42);
    let reach = Vec2::new(ratio[0] + ratio[2] * depth.x, ratio[1] - ratio[2] * depth.y);
    let margin = 26.0;
    let scale = ((rect.width() - margin) / reach.x).min((rect.height() - margin) / reach.y);
    let scale = scale.max(8.0);
    let lengths = Vec2::new(ratio[0] * scale, ratio[1] * scale);
    let depth_length = ratio[2] * scale;
    let extent = reach * scale;
    let origin = Vec2::new(
        rect.center().x - extent.x * 0.5,
        rect.center().y + extent.y * 0.5,
    );
    let corner = |x: f32, y: f32, z: f32| {
        origin
            + Vec2::new(x * lengths.x, 0.0)
            + Vec2::new(0.0, -y * lengths.y)
            + depth * (z * depth_length)
    };
    let faint = palette.outline_variant().with_alpha(0.55);
    let coordinate = |flag: bool| f32::from(u8::from(flag));
    for vertex in 0..8u8 {
        let bits = [0, 1, 2].map(|axis| vertex & (1u8 << axis) != 0);
        for axis in 0..3 {
            if bits[axis] {
                continue;
            }
            let mut end = bits;
            end[axis] = true;
            painter.segment(
                corner(
                    coordinate(bits[0]),
                    coordinate(bits[1]),
                    coordinate(bits[2]),
                ),
                corner(coordinate(end[0]), coordinate(end[1]), coordinate(end[2])),
                1.0,
                faint,
            );
        }
    }
    for axis in 0..3 {
        let mut end = [false; 3];
        end[axis] = true;
        let tip = corner(coordinate(end[0]), coordinate(end[1]), coordinate(end[2]));
        let active = hover == Some(axis);
        let color = if known[axis] {
            palette.primary()
        } else {
            palette.warning()
        };
        let color = if hover.is_some() && !active {
            color.with_alpha(0.4)
        } else {
            color
        };
        if active {
            painter.segment(origin, tip, 10.0, color.with_alpha(0.22));
        }
        let width = if active { 3.2 } else { 2.0 };
        if known[axis] {
            painter.segment(origin, tip, width, color);
            let direction = (tip - origin).normalize_or_zero();
            let perpendicular =
                Vec2::new(-direction.y, direction.x) * if active { 5.0 } else { 4.0 };
            for point in [origin, tip] {
                painter.segment(
                    point - perpendicular,
                    point + perpendicular,
                    width * 0.75,
                    color,
                );
            }
        } else {
            dashed(painter, origin, tip, width, color);
        }
        let anchor = match axis {
            0 => Vec2::new(tip.x - 4.0, tip.y + 5.0),
            1 => Vec2::new(tip.x - 12.0, tip.y - 6.0),
            _ => Vec2::new(tip.x + 5.0, tip.y - 2.0),
        };
        let label = if active { palette.on_surface() } else { color };
        painter.text_at(anchor, ["X", "Y", "Z"][axis], TextStyle::new(font, label));
    }
}

fn paint_provenance(
    painter: &mut grana_ui::Painter,
    rect: Rect,
    known: bool,
    active: bool,
    dim: bool,
    palette: grana_ui::Palette,
) {
    let rect = rect.shrink2(Vec2::new(4.0, 0.0));
    let y = rect.center().y;
    let from = Vec2::new(rect.min.x, y);
    let to = Vec2::new(rect.max.x, y);
    let alpha = if dim { 0.35 } else { 1.0 };
    let width = if active { 2.2 } else { 1.5 };
    if !known {
        dashed(
            painter,
            from,
            to,
            width,
            palette.warning().with_alpha(alpha),
        );
        return;
    }
    let color = palette.primary().with_alpha(alpha);
    painter.segment(from, to, width, color);
    let cap = if active { 5.0 } else { 4.0 };
    for point in [from, to] {
        painter.segment(
            Vec2::new(point.x, y - cap),
            Vec2::new(point.x, y + cap),
            width,
            color,
        );
    }
    let tick = if active { 2.6 } else { 2.0 };
    for step in 1..5 {
        let x = from.x + (to.x - from.x) * step as f32 / 5.0;
        painter.segment(
            Vec2::new(x, y - tick),
            Vec2::new(x, y + tick),
            if active { 1.4 } else { 1.0 },
            color.with_alpha(alpha * if active { 0.9 } else { 0.7 }),
        );
    }
}

fn dashed(painter: &mut grana_ui::Painter, from: Vec2, to: Vec2, width: f32, color: Color) {
    const DASH: f32 = 5.0;
    const GAP: f32 = 4.0;
    let length = (to - from).length();
    if length <= 0.0 {
        return;
    }
    let mut offset = 0.0;
    while offset < length {
        let end = (offset + DASH).min(length);
        painter.segment(
            from.lerp(to, offset / length),
            from.lerp(to, end / length),
            width,
            color,
        );
        offset += DASH + GAP;
    }
}
