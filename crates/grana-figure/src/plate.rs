use glam::Vec2;
use grana_canvas::{
    Align, Border, Color, Corners, Fill, Painter, Recorder, Rect, TextStyle, Theme, TypeStyle,
};
use grana_core::Space;
use grana_graphics::Raster;
use grana_graphics::vector::{Image, Picture};
use serde::{Deserialize, Serialize};

use crate::render::{draw_legend, format_length, nice_length};
use crate::{LegendItem, Scale};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PlateLayout {
    Well,
    Field,
}

impl PlateLayout {
    pub fn name(self) -> &'static str {
        match self {
            Self::Well => "well",
            Self::Field => "field",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Well => "per well",
            Self::Field => "per field",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlateField {
    pub well: String,
    pub row: usize,
    pub column: usize,
    pub field: usize,
}

#[derive(Clone, Debug)]
pub struct PlateCellPlan {
    pub label: String,
    pub detail: String,
    pub well: Option<String>,
    pub row: Option<usize>,
    pub column: Option<usize>,
    pub field: Option<usize>,
}

#[derive(Clone, Debug)]
pub struct PlateGrid {
    pub columns: usize,
    pub row_labels: Vec<String>,
    pub column_labels: Vec<String>,
    pub cells: Vec<PlateCellPlan>,
}

pub fn plan_plate(
    plate_rows: usize,
    plate_columns: usize,
    row_names: &[String],
    column_names: &[String],
    fields: &[PlateField],
    layout: PlateLayout,
    filtered: bool,
) -> Option<PlateGrid> {
    if fields.is_empty() {
        return None;
    }
    let mut sorted = fields.to_vec();
    sorted.sort_by(|left, right| {
        (left.row, left.column, left.field, left.well.as_str()).cmp(&(
            right.row,
            right.column,
            right.field,
            right.well.as_str(),
        ))
    });
    match layout {
        PlateLayout::Well if !filtered => {
            let rows = plate_rows.max(1);
            let columns = plate_columns.max(1);
            let mut cells = Vec::with_capacity(rows * columns);
            for row in 0..rows {
                for column in 0..columns {
                    let matched = sorted
                        .iter()
                        .filter(|field| field.row == row && field.column == column)
                        .collect::<Vec<_>>();
                    let label = matched.first().map_or_else(
                        || {
                            format!(
                                "{}{}",
                                row_names.get(row).map_or("", String::as_str),
                                column_names.get(column).map_or("", String::as_str)
                            )
                        },
                        |field| field.well.clone(),
                    );
                    match matched.first() {
                        Some(first) => {
                            let detail = match matched.len() {
                                1 => String::new(),
                                count => format!("{count} fields"),
                            };
                            cells.push(PlateCellPlan {
                                label,
                                detail,
                                well: Some(first.well.clone()),
                                row: Some(row),
                                column: Some(column),
                                field: Some(first.field),
                            });
                        }
                        None => cells.push(PlateCellPlan {
                            label,
                            detail: String::new(),
                            well: None,
                            row: Some(row),
                            column: Some(column),
                            field: None,
                        }),
                    }
                }
            }
            Some(PlateGrid {
                columns,
                row_labels: row_names.to_vec(),
                column_labels: column_names.to_vec(),
                cells,
            })
        }
        PlateLayout::Well => {
            let mut wells = Vec::<(String, usize, usize, usize)>::new();
            for field in &sorted {
                if !wells.iter().any(|held| {
                    held.0 == field.well && held.1 == field.row && held.2 == field.column
                }) {
                    wells.push((field.well.clone(), field.row, field.column, field.field));
                }
            }
            wells.sort_by(|left, right| {
                (left.1, left.2, left.0.as_str()).cmp(&(right.1, right.2, right.0.as_str()))
            });
            let columns = wells.len().min(plate_columns.max(1)).max(1);
            let cells = wells
                .into_iter()
                .map(|(well, row, column, field)| PlateCellPlan {
                    label: well.clone(),
                    detail: format!("field {}", field + 1),
                    well: Some(well),
                    row: Some(row),
                    column: Some(column),
                    field: Some(field),
                })
                .collect();
            Some(PlateGrid {
                columns,
                row_labels: Vec::new(),
                column_labels: Vec::new(),
                cells,
            })
        }
        PlateLayout::Field => {
            let count = sorted.len();
            let root = (count as f64).sqrt().ceil() as usize;
            let columns = root.clamp(1, 12);
            let cells = sorted
                .into_iter()
                .map(|field| PlateCellPlan {
                    label: field.well.clone(),
                    detail: format!("field {}", field.field + 1),
                    well: Some(field.well),
                    row: Some(field.row),
                    column: Some(field.column),
                    field: Some(field.field),
                })
                .collect();
            Some(PlateGrid {
                columns,
                row_labels: Vec::new(),
                column_labels: Vec::new(),
                cells,
            })
        }
    }
}

const MARGIN: f32 = 48.0;
const GAP: f32 = 18.0;
const TITLE_HEIGHT: f32 = 42.0;
const SUBTITLE_HEIGHT: f32 = 28.0;
const LABEL_HEIGHT: f32 = 24.0;
const ROW_LABEL_WIDTH: f32 = 34.0;
const CAPTION_HEIGHT: f32 = 42.0;
const CAPTION_GAP: f32 = 6.0;
const LEGEND_HEADER: f32 = 34.0;
const LEGEND_ROW: f32 = 38.0;
const FOOTER_HEADER: f32 = 30.0;
const FOOTER_ROW: f32 = 20.0;
const SCALE_TARGET: f32 = 80.0;
const SCALE_MARGIN: f32 = 10.0;
const SCALE_HEIGHT: f32 = 22.0;

pub struct PlateCell<'a> {
    pub label: String,
    pub detail: String,
    pub image: Option<&'a Raster>,
    pub world_per_point: f32,
    pub space: Space,
}

pub struct PlateSheet<'a> {
    pub title: String,
    pub subtitle: String,
    pub row_labels: Vec<String>,
    pub column_labels: Vec<String>,
    pub columns: usize,
    pub cell_size: [u32; 2],
    pub cells: Vec<PlateCell<'a>>,
    pub legends: Vec<LegendItem>,
    pub footer: Vec<String>,
    pub scale: Scale,
}

struct CellSlot {
    body: Rect,
    caption: Rect,
}

struct Layout {
    size: [u32; 2],
    title: Option<Rect>,
    subtitle: Option<Rect>,
    columns: Vec<Rect>,
    rows: Vec<Rect>,
    cells: Vec<CellSlot>,
    legend: Option<Rect>,
    footer: Rect,
    footer_height: f32,
}

fn layout(sheet: &PlateSheet<'_>) -> Layout {
    let columns_count = sheet.columns.clamp(1, sheet.cells.len().max(1));
    let rows_count = sheet.cells.len().div_ceil(columns_count);
    let cell_w = sheet.cell_size[0] as f32;
    let cell_h = sheet.cell_size[1] as f32;
    let label_w = if sheet.row_labels.is_empty() {
        0.0
    } else {
        ROW_LABEL_WIDTH + GAP * 0.5
    };
    let grid_width = columns_count as f32 * cell_w + (columns_count.saturating_sub(1)) as f32 * GAP;
    let width = (2.0 * MARGIN + label_w + grid_width).ceil() as u32;
    let mut top = MARGIN;
    let title = (!sheet.title.trim().is_empty()).then(|| {
        let rect = Rect::from_min_size(
            Vec2::new(MARGIN, top),
            Vec2::new(width as f32 - 2.0 * MARGIN, TITLE_HEIGHT - 6.0),
        );
        top += TITLE_HEIGHT;
        rect
    });
    let subtitle = (!sheet.subtitle.trim().is_empty()).then(|| {
        let rect = Rect::from_min_size(
            Vec2::new(MARGIN, top),
            Vec2::new(width as f32 - 2.0 * MARGIN, SUBTITLE_HEIGHT - 6.0),
        );
        top += SUBTITLE_HEIGHT;
        rect
    });
    if title.is_some() || subtitle.is_some() {
        top += GAP * 0.5;
    }
    let grid_left = MARGIN + label_w;
    let mut column_rects = Vec::new();
    if !sheet.column_labels.is_empty() {
        for column in 0..columns_count {
            column_rects.push(Rect::from_min_size(
                Vec2::new(grid_left + column as f32 * (cell_w + GAP), top),
                Vec2::new(cell_w, LABEL_HEIGHT - 4.0),
            ));
        }
        top += LABEL_HEIGHT;
    }
    let mut row_rects = Vec::new();
    let mut cells = Vec::with_capacity(sheet.cells.len());
    let grid_top = top;
    for row in 0..rows_count {
        let row_top = grid_top + row as f32 * (cell_h + CAPTION_HEIGHT + GAP);
        if !sheet.row_labels.is_empty() {
            row_rects.push(Rect::from_min_size(
                Vec2::new(MARGIN, row_top + (cell_h - 20.0) * 0.5),
                Vec2::new(ROW_LABEL_WIDTH, 20.0),
            ));
        }
        for column in 0..columns_count {
            let index = row * columns_count + column;
            if index >= sheet.cells.len() {
                break;
            }
            let origin = Vec2::new(grid_left + column as f32 * (cell_w + GAP), row_top);
            let body = Rect::from_min_size(origin, Vec2::new(cell_w, cell_h));
            let caption = Rect::from_min_size(
                Vec2::new(origin.x, body.max.y + CAPTION_GAP),
                Vec2::new(cell_w, CAPTION_HEIGHT - CAPTION_GAP),
            );
            cells.push(CellSlot { body, caption });
        }
    }
    let grid_height =
        rows_count as f32 * (cell_h + CAPTION_HEIGHT) + rows_count.saturating_sub(1) as f32 * GAP;
    top = grid_top + grid_height + GAP;
    let legend = (!sheet.legends.is_empty()).then(|| {
        let height = LEGEND_HEADER + sheet.legends.len() as f32 * LEGEND_ROW;
        let rect = Rect::from_min_size(
            Vec2::new(MARGIN, top),
            Vec2::new(width as f32 - 2.0 * MARGIN, height),
        );
        top += height + GAP;
        rect
    });
    let footer_height = if sheet.footer.is_empty() {
        0.0
    } else {
        FOOTER_HEADER + sheet.footer.len() as f32 * FOOTER_ROW + GAP
    };
    let footer = Rect::from_min_size(
        Vec2::new(MARGIN, top),
        Vec2::new(width as f32 - 2.0 * MARGIN, footer_height),
    );
    if footer_height > 0.0 {
        top += footer_height;
    }
    let height = (top - GAP + MARGIN).ceil().max(MARGIN * 2.0) as u32;
    Layout {
        size: [width, height],
        title,
        subtitle,
        columns: column_rects,
        rows: row_rects,
        cells,
        legend,
        footer,
        footer_height,
    }
}

fn shared_scale(sheet: &PlateSheet<'_>) -> Option<f32> {
    if !sheet.scale.enabled {
        return None;
    }
    if let Some(length) = sheet.scale.length {
        return Some(length);
    }
    let mut smallest = f32::INFINITY;
    for cell in &sheet.cells {
        if cell.image.is_some() && cell.world_per_point.is_finite() && cell.world_per_point > 0.0 {
            smallest = smallest.min(cell.world_per_point);
        }
    }
    smallest
        .is_finite()
        .then(|| nice_length(SCALE_TARGET * smallest))
}

pub fn page(
    sheet: &PlateSheet<'_>,
) -> Result<grana_graphics::vector::Page, grana_base::fault::Fault> {
    assert!(
        !sheet.cells.is_empty(),
        "a plate sheet lays out at least one cell"
    );
    let layout = layout(sheet);
    let theme = Theme::dark();
    let palette = theme.palette;
    let full = Rect::from_min_size(
        Vec2::ZERO,
        Vec2::new(layout.size[0] as f32, layout.size[1] as f32),
    );
    let background = [grana_canvas::Mark::Rect {
        rect: full,
        corners: Corners::ZERO,
        color: palette.surface_dim(),
        clip: Rect::ZERO,
    }];
    let mut page = grana_page::canvas(layout.size, &background)?;
    for (cell, slot) in sheet.cells.iter().zip(&layout.cells) {
        if let Some(raster) = cell.image {
            let rect = grana_graphics::vector::Rect::new(
                slot.body.min.to_array(),
                slot.body.max.to_array(),
            );
            page.push_picture(Picture::new(
                Image::new(raster.size(), raster.pixels().to_vec()),
                rect,
            ));
        }
    }
    let scale = shared_scale(sheet);
    let mut recorder = Recorder::new(theme);
    let marks = recorder.marks(full.size(), |painter: &mut Painter| {
        if let Some(rect) = layout.title {
            painter.text_in(
                rect,
                sheet.title.trim(),
                TextStyle::new(TypeStyle::new(26.0, 600.0, 34.0), palette.on_surface())
                    .truncating(),
                Align::Start,
            );
        }
        if let Some(rect) = layout.subtitle {
            painter.text_in(
                rect,
                sheet.subtitle.trim(),
                TextStyle::new(
                    TypeStyle::new(13.0, 450.0, 18.0),
                    palette.on_surface_variant(),
                )
                .truncating(),
                Align::Start,
            );
        }
        for (label, rect) in sheet.column_labels.iter().zip(&layout.columns) {
            painter.text_in(
                *rect,
                label,
                TextStyle::new(
                    TypeStyle::new(11.5, 600.0, 16.0),
                    palette.on_surface_variant(),
                )
                .aligned(Align::Center),
                Align::Center,
            );
        }
        for (label, rect) in sheet.row_labels.iter().zip(&layout.rows) {
            painter.text_in(
                *rect,
                label,
                TextStyle::new(
                    TypeStyle::new(11.5, 600.0, 16.0),
                    palette.on_surface_variant(),
                )
                .aligned(Align::Center),
                Align::Center,
            );
        }
        for (cell, slot) in sheet.cells.iter().zip(&layout.cells) {
            draw_cell(painter, &theme, sheet, cell, slot, scale);
        }
        if let Some(rect) = layout.legend {
            draw_legend(painter, &theme, rect, &sheet.legends);
        }
        if layout.footer_height > 0.0 && !sheet.footer.is_empty() {
            let header = Rect::from_min_size(
                layout.footer.min,
                Vec2::new(layout.footer.width(), FOOTER_HEADER - 6.0),
            );
            painter.text_in(
                header,
                "Products",
                TextStyle::new(
                    TypeStyle::new(14.0, 600.0, 20.0),
                    palette.on_surface_variant(),
                ),
                Align::Start,
            );
            let style = TextStyle::new(
                TypeStyle::new(11.5, 400.0, 16.0),
                palette.on_surface_variant(),
            )
            .truncating();
            for (index, line) in sheet.footer.iter().enumerate() {
                let rect = Rect::from_min_size(
                    Vec2::new(
                        layout.footer.min.x,
                        layout.footer.min.y + FOOTER_HEADER + index as f32 * FOOTER_ROW,
                    ),
                    Vec2::new(layout.footer.width(), FOOTER_ROW),
                );
                painter.text_in(rect, line, style, Align::Start);
            }
        }
    });
    grana_page::push(&mut page, &marks)?;
    Ok(page)
}

fn draw_cell(
    painter: &mut Painter,
    theme: &Theme,
    sheet: &PlateSheet<'_>,
    cell: &PlateCell<'_>,
    slot: &CellSlot,
    scale: Option<f32>,
) {
    let palette = theme.palette;
    let outline = palette.outline_variant().with_alpha(0.45);
    let body = slot.body;
    match cell.image {
        Some(_) => {
            painter.outlined(
                body,
                Corners::all(8.0),
                Fill::None,
                Border {
                    width: 1.0,
                    color: outline,
                },
            );
            if sheet.scale.enabled
                && let Some(length) = scale
            {
                draw_scale_bar_in(painter, body, cell.world_per_point, length, cell.space);
            }
        }
        None => {
            painter.outlined(
                body,
                Corners::all(8.0),
                Fill::Solid(palette.surface_container_low()),
                Border {
                    width: 1.0,
                    color: outline,
                },
            );
            painter.text_in(
                body.shrink(12.0),
                "not imaged",
                TextStyle::new(
                    TypeStyle::new(11.5, 500.0, 16.0),
                    palette.on_surface_variant(),
                )
                .aligned(Align::Center),
                Align::Center,
            );
        }
    }
    let caption = slot.caption;
    let label_style =
        TextStyle::new(TypeStyle::new(13.0, 600.0, 18.0), palette.on_surface()).truncating();
    if !cell.label.trim().is_empty() {
        painter.text_in(caption, cell.label.trim(), label_style, Align::Start);
    }
    if !cell.detail.trim().is_empty() {
        let style = TextStyle::new(
            TypeStyle::new(11.0, 450.0, 16.0),
            palette.on_surface_variant(),
        )
        .truncating()
        .aligned(Align::End);
        painter.text_in(caption, cell.detail.trim(), style, Align::End);
    }
}

fn draw_scale_bar_in(
    painter: &mut Painter,
    body: Rect,
    world_per_point: f32,
    length: f32,
    space: Space,
) {
    if !(world_per_point.is_finite() && world_per_point > 0.0 && length.is_finite() && length > 0.0)
    {
        return;
    }
    let points = length / world_per_point;
    if !(points.is_finite() && points >= 8.0) {
        return;
    }
    let label = format_length(length, space);
    let style = TextStyle::new(
        TypeStyle::new(11.0, 500.0, 15.0),
        Color::rgba(1.0, 1.0, 1.0, 0.92),
    );
    let label_width = painter.measure(&label, style).x;
    let width = points + label_width + 30.0;
    if width > body.width() - 2.0 * SCALE_MARGIN {
        return;
    }
    let left = body.min.x + SCALE_MARGIN;
    let bottom = body.max.y - SCALE_MARGIN;
    let pill = Rect::from_min_size(
        Vec2::new(left, bottom - SCALE_HEIGHT),
        Vec2::new(width, SCALE_HEIGHT),
    );
    painter.outlined(
        pill,
        Corners::capsule(),
        Fill::Solid(Color::black_alpha(0.55)),
        Border {
            width: 1.0,
            color: Color::white_alpha(0.14),
        },
    );
    let line_y = bottom - 7.0;
    let bar_left = left + 10.0;
    let bar_right = bar_left + points;
    let color = Color::rgba(1.0, 1.0, 1.0, 0.94);
    painter.segment(
        Vec2::new(bar_left, line_y),
        Vec2::new(bar_right, line_y),
        1.6,
        color,
    );
    painter.segment(
        Vec2::new(bar_left, line_y - 3.5),
        Vec2::new(bar_left, line_y + 3.5),
        1.6,
        color,
    );
    painter.segment(
        Vec2::new(bar_right, line_y - 3.5),
        Vec2::new(bar_right, line_y + 3.5),
        1.6,
        color,
    );
    let label_rect = Rect::from_min_size(
        Vec2::new(bar_right + 7.0, bottom - SCALE_HEIGHT),
        Vec2::new(label_width + 4.0, SCALE_HEIGHT),
    );
    painter.text_in(label_rect, &label, style, Align::Center);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn field(well: &str, row: usize, column: usize, field: usize) -> PlateField {
        PlateField {
            well: well.to_string(),
            row,
            column,
            field,
        }
    }

    #[test]
    fn plate_plan_grids_wells_fields_and_filters() {
        let rows = vec!["A".to_string(), "B".to_string()];
        let columns = vec!["01".to_string(), "02".to_string()];
        let fields = vec![
            field("A01", 0, 0, 0),
            field("A01", 0, 0, 1),
            field("B02", 1, 1, 0),
        ];
        let grid = plan_plate(2, 2, &rows, &columns, &fields, PlateLayout::Well, false).unwrap();
        assert_eq!(grid.columns, 2);
        assert_eq!(grid.row_labels, rows);
        assert_eq!(grid.column_labels, columns);
        assert_eq!(grid.cells.len(), 4);
        assert_eq!(grid.cells[0].label, "A01");
        assert_eq!(grid.cells[0].detail, "2 fields");
        assert_eq!(grid.cells[0].field, Some(0));
        assert_eq!(grid.cells[1].label, "A02");
        assert_eq!(grid.cells[1].field, None);
        assert_eq!(grid.cells[3].label, "B02");
        assert_eq!(grid.cells[3].detail, "");
        let filtered =
            plan_plate(2, 2, &rows, &columns, &fields[1..], PlateLayout::Well, true).unwrap();
        assert_eq!(filtered.columns, 2);
        assert!(filtered.row_labels.is_empty());
        assert_eq!(filtered.cells.len(), 2);
        assert_eq!(filtered.cells[0].label, "A01");
        assert_eq!(filtered.cells[0].detail, "field 2");
        assert_eq!(filtered.cells[0].field, Some(1));
        assert_eq!(filtered.cells[1].label, "B02");
        assert_eq!(filtered.cells[1].detail, "field 1");
        let fields_grid =
            plan_plate(2, 2, &rows, &columns, &fields, PlateLayout::Field, false).unwrap();
        assert_eq!(fields_grid.columns, 2);
        assert_eq!(fields_grid.cells.len(), 3);
        assert_eq!(fields_grid.cells[0].detail, "field 1");
        assert_eq!(fields_grid.cells[1].detail, "field 2");
        assert_eq!(fields_grid.cells[2].label, "B02");
        assert!(plan_plate(2, 2, &rows, &columns, &[], PlateLayout::Well, false).is_none());
    }
}
