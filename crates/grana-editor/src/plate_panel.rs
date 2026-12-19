use std::hash::{Hash, Hasher};

use glam::Vec2;
use grana_session::{Command, PlateView, Well};
use grana_ui::{
    Align, Bitmap, BuildContext, Color, Corners, Edges, Element, Icon, Key, Layout as UiLayout,
    Length, Level, Rect, Role, TextStyle, TypeStyle,
};

use crate::message::Message;
use crate::state::View;
use crate::view;

const GAP: f32 = 6.0;
const PER_ROW: usize = 6;
const STAGE_PAD: f32 = 24.0;

pub(crate) fn stage<'a>(
    ctx: &mut BuildContext<'_, Message>,
    state: &'a View<'a>,
    rect: Rect,
) -> Element<'a, Message> {
    let theme = *ctx.theme();
    let right = STAGE_PAD + crate::panel::VIEW_RAIL_WIDTH + crate::panel::MARGIN;
    let width = (rect.width() - STAGE_PAD - right).max(320.0);
    let column = grana_ui::column()
        .padding(Edges {
            left: STAGE_PAD,
            top: STAGE_PAD,
            right,
            bottom: STAGE_PAD,
        })
        .children([view(ctx, state, width)]);
    let scroll =
        grana_ui::widget::scroll_list(Key::new("plate.scroll"), Length::Fill, None, 0.0, [column])
            .at(rect);
    let surface = grana_ui::Surface::fill(theme.palette.surface_dim());
    Element::new(UiLayout::column())
        .named("plate.stage")
        .at(rect)
        .background(surface)
        .children([scroll])
}

pub(crate) fn view<'a>(
    ctx: &mut BuildContext<'_, Message>,
    state: &'a View<'a>,
    width: f32,
) -> Element<'a, Message> {
    let language = ctx.language();
    let Some(plate) = state.plate.as_ref() else {
        return view::empty_state(ctx, Icon::Grid, grana_i18n::plate::no_plate(language));
    };
    let mut children = vec![grid_card(ctx, plate, width)];
    if let Some(well) = plate.selected_well() {
        children.push(fields(ctx, plate, well));
    }
    grana_ui::column()
        .gap(12.0)
        .width(Length::Fill)
        .children(children)
}

fn grid_card<'a>(
    ctx: &mut BuildContext<'_, Message>,
    view: &PlateView<'_>,
    width: f32,
) -> Element<'a, Message> {
    let language = ctx.language();
    let plate = view.plate;
    let fields = plate.len();
    let wells = plate.wells().len();
    let previews = grana_i18n::plate::summary(language, fields);
    let title = view::card_title(
        ctx,
        Icon::Grid,
        plate.name(),
        Some(&grana_i18n::plate::grid_detail(
            language,
            plate.rows(),
            plate.columns(),
            wells,
            &previews,
        )),
    )
    .width(Length::Fill);
    let header = grana_ui::row()
        .width(Length::Fill)
        .gap(8.0)
        .align(Align::Center)
        .children([title]);

    let selected = view.selected_well();
    let side = cell_side(plate.columns(), width);
    let columns = plate.columns();
    let mut rows = Vec::with_capacity(plate.rows());
    for row in 0..plate.rows() {
        let mut cells = Vec::with_capacity(columns);
        for column in 0..columns {
            cells.push(cell(
                ctx,
                view,
                plate.well(row, column),
                selected,
                row * columns + column,
                side,
            ));
        }
        rows.push(
            grana_ui::row()
                .gap(GAP)
                .align(Align::Center)
                .children(cells),
        );
    }
    view::card(
        ctx,
        10.0,
        vec![header, grana_ui::column().gap(GAP).children(rows)],
    )
}

struct Cell {
    present: bool,
    active: bool,
    lit: bool,
    label: String,
    thumbnail: Option<Bitmap>,
    font: TypeStyle,
}

impl Hash for Cell {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.present.hash(state);
        self.active.hash(state);
        self.lit.hash(state);
        self.label.hash(state);
        self.thumbnail.as_ref().map(Bitmap::identity).hash(state);
        self.font.hash(state);
    }
}

fn cell<'a>(
    ctx: &mut BuildContext<'_, Message>,
    view: &PlateView<'_>,
    well: Option<&Well>,
    selected: Option<&Well>,
    slot: usize,
    side: f32,
) -> Element<'a, Message> {
    let theme = *ctx.theme();
    let palette = theme.palette;
    let active = well.is_some_and(|well| selected.is_some_and(|held| std::ptr::eq(held, well)));
    let present = well.is_some();
    let label = well.map_or_else(String::new, |well| well.label().to_string());
    let font = theme.font(Level::Caption);
    let thumbnail = well
        .and_then(|well| well.fields().first())
        .and_then(|field| view.thumbnail(field.series()))
        .cloned();
    let lit = thumbnail.is_some();
    let props = Cell {
        present,
        active,
        lit,
        label: label.clone(),
        thumbnail,
        font,
    };
    let element = grana_ui::canvas(Length::Fixed(side), side)
        .view(props, move |cell, painter, info| {
            let rect = info.rect;
            let engaged = info.hover.max(info.press);
            let corners = Corners::all(if cell.active { 14.0 } else { 8.0 });
            if cell.present {
                let fill = if cell.active {
                    palette.secondary_container()
                } else {
                    palette
                        .surface_container_high()
                        .lerp(palette.surface_container_highest(), engaged)
                };
                painter.rect(rect, corners, fill);
            } else {
                painter.rect(rect, corners, palette.surface_container_lowest());
            }
            if let Some(bitmap) = &cell.thumbnail {
                let inner = if cell.active { rect.shrink(3.0) } else { rect };
                painter.bitmap(inner, Corners::all(8.0), bitmap);
            }
            if cell.present {
                let tint = if cell.lit {
                    Color::white_alpha(0.95)
                } else if cell.active {
                    palette.on_secondary_container()
                } else {
                    palette
                        .on_surface_variant()
                        .lerp(palette.on_surface(), engaged)
                };
                let style = TextStyle::new(cell.font, tint).aligned(Align::Center);
                let ink = painter.measure(&cell.label, style);
                let pill = if cell.lit {
                    Rect::from_min_size(
                        Vec2::new(rect.min.x + 5.0, rect.max.y - 20.0),
                        Vec2::new(ink.x + 12.0, 15.0),
                    )
                } else {
                    Rect::from_center_size(rect.center(), Vec2::new(ink.x + 16.0, 18.0))
                };
                if cell.lit {
                    painter.rect(pill, Corners::capsule(), Color::black_alpha(0.68));
                }
                painter.text_in(pill, &cell.label, style, Align::Center);
            }
        })
        .key(Key::index("plate.cell", slot));
    match well.and_then(|well| well.fields().first()) {
        Some(field) => {
            let detail = grana_i18n::plate::well_fields(
                ctx.language(),
                &label,
                well.map_or(0, |well| well.fields().len()),
            );
            let series = field.series();
            element
                .tooltip(&detail)
                .press(Message::Command(Command::SelectField(series)))
        }
        None => element,
    }
}

fn fields<'a>(
    ctx: &mut BuildContext<'_, Message>,
    view: &PlateView<'_>,
    well: &Well,
) -> Element<'a, Message> {
    let language = ctx.language();
    let count = well.fields().len();
    let mut children = vec![view::section_header(
        ctx,
        &grana_i18n::plate::well_header(language, well.label()),
        Some(&grana_i18n::plate::field_count(language, count)),
    )];
    if well.fields().is_empty() {
        children.push(view::weak(ctx, grana_i18n::plate::no_field(language)));
    }
    let mut buttons = Vec::new();
    for (index, field) in well.fields().iter().enumerate() {
        let selected = field.series() == view.selected;
        let role = if selected {
            Role::Tonal
        } else {
            Role::SurfaceHigh
        };
        let name = field.name().strip_prefix(well.label()).map_or_else(
            || grana_i18n::plate::field_name(language, index + 1),
            |suffix| grana_i18n::plate::field_suffix(language, suffix.trim_start_matches('/')),
        );
        buttons.push(
            view::button(ctx, &name, role)
                .named(&format!("plate.field.{index}"))
                .press(Message::Command(Command::SelectField(field.series()))),
        );
    }
    children.push(ctx.button_group_grid(PER_ROW, buttons));
    view::card(ctx, 8.0, children)
}

fn cell_side(columns: usize, width: f32) -> f32 {
    let count = columns.max(1) as f32;
    let span = (width - 24.0 - GAP * (count - 1.0)).max(0.0) / count;
    span.clamp(24.0, 116.0)
}
