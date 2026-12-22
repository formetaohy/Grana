use std::collections::BTreeMap;

use grana_canvas::{Align, Corners, Painter, Recorder, Rect, TextStyle, Theme, TypeStyle, Vec2};

use crate::comparison::comparison_of;
use crate::quality::Quality;

pub struct PlateSample {
    pub plate: String,
    pub well: String,
    pub row: usize,
    pub column: usize,
    pub field: usize,
    pub dataset: String,
    pub status: String,
    pub quality: Vec<Quality>,
}

#[derive(Clone, Debug, Default)]
pub struct PlateTable {
    headers: Vec<String>,
    rows: Vec<Vec<String>>,
}

impl PlateTable {
    pub fn headers(&self) -> &[String] {
        &self.headers
    }

    pub fn rows(&self) -> &[Vec<String>] {
        &self.rows
    }

    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    pub fn csv(&self) -> String {
        let header = self.headers.iter().map(String::as_str).collect::<Vec<_>>();
        let mut lines = vec![grana_measure::csv::line(&header)];
        for row in &self.rows {
            let cells = row.iter().map(String::as_str).collect::<Vec<_>>();
            lines.push(grana_measure::csv::line(&cells));
        }
        lines.concat()
    }

    pub fn for_plate(&self, plate: &str) -> Self {
        let Some(index) = self.headers.iter().position(|header| header == "plate") else {
            return self.clone();
        };
        let rows = self
            .rows
            .iter()
            .filter(|row| row.get(index).is_some_and(|value| value == plate))
            .cloned()
            .collect();
        Self {
            headers: self.headers.clone(),
            rows,
        }
    }
}

#[derive(Clone, Debug)]
pub struct PlatePage {
    pub label: String,
    pub detail: String,
    pub records: Vec<usize>,
}

#[derive(Clone, Debug)]
pub struct PlatePanel {
    pub name: String,
    pub title: String,
    pub subtitle: String,
    pub layout: String,
    pub facts: Vec<(String, String)>,
    pub overview: Option<Vec<u8>>,
    pub table: Option<PlateTable>,
    pub pages: Vec<PlatePage>,
}

#[derive(Clone, Copy)]
struct Position {
    row: usize,
    column: usize,
}

#[derive(Clone, Default)]
struct Counts {
    fields: usize,
    ok: usize,
    resumed: usize,
    failed: usize,
}

pub fn table_of(samples: &[PlateSample]) -> Option<PlateTable> {
    if samples.is_empty() {
        return None;
    }
    let mut positions = BTreeMap::<(String, String), Position>::new();
    let mut counts = BTreeMap::<(String, String), Counts>::new();
    for sample in samples {
        let key = (sample.plate.clone(), sample.well.clone());
        positions.entry(key.clone()).or_insert(Position {
            row: sample.row,
            column: sample.column,
        });
        let entry = counts.entry(key).or_default();
        entry.fields += 1;
        match sample.status.as_str() {
            "ok" => entry.ok += 1,
            "resumed" => entry.resumed += 1,
            "failed" | "cancelled" => entry.failed += 1,
            _ => {}
        }
    }
    let mut grouped = Vec::new();
    for sample in samples {
        for quality in &sample.quality {
            let mut quality = quality.clone();
            quality.group = format!("{}\u{1f}{}", sample.plate, sample.well);
            quality.dataset = sample.dataset.clone();
            grouped.push(quality);
        }
    }
    let report = comparison_of(grouped.iter());
    let mut headers = vec![
        "plate".to_string(),
        "well".to_string(),
        "row".to_string(),
        "column".to_string(),
        "set_key".to_string(),
        "set".to_string(),
        "kind".to_string(),
        "fields".to_string(),
        "ok".to_string(),
        "resumed".to_string(),
        "failed".to_string(),
        "images".to_string(),
        "objects".to_string(),
    ];
    headers.extend(
        report
            .metrics
            .iter()
            .map(|metric| format!("{}_mean", metric.header())),
    );
    headers.extend(
        report
            .metrics
            .iter()
            .map(|metric| format!("{}_std", metric.header())),
    );
    let mut rows = Vec::new();
    for row in &report.groups {
        let Some((plate, well)) = row.group.split_once('\u{1f}') else {
            continue;
        };
        let key = (plate.to_string(), well.to_string());
        let Some(position) = positions.get(&key) else {
            continue;
        };
        let count = counts.get(&key).cloned().unwrap_or_default();
        let mut values = vec![
            plate.to_string(),
            well.to_string(),
            position.row.to_string(),
            position.column.to_string(),
            row.key.clone(),
            row.name.clone(),
            row.kind.clone(),
            count.fields.to_string(),
            count.ok.to_string(),
            count.resumed.to_string(),
            count.failed.to_string(),
            row.images.to_string(),
            row.objects.to_string(),
        ];
        for (index, metric) in report.metrics.iter().enumerate() {
            values.push(grana_measure::optional(row.value(index), metric.decimals()));
        }
        for (index, metric) in report.metrics.iter().enumerate() {
            values.push(grana_measure::optional(
                row.deviation(index),
                metric.decimals(),
            ));
        }
        rows.push(values);
    }
    Some(PlateTable { headers, rows })
}

pub fn table(samples: &[PlateSample]) -> Option<String> {
    table_of(samples).map(|table| table.csv())
}

const PAGE_WIDTH: u32 = 1600;
const PAGE_MARGIN: f32 = 48.0;
const TITLE_HEIGHT: f32 = 46.0;
const FACT_HEIGHT: f32 = 22.0;
const TABLE_HEADER_HEIGHT: f32 = 30.0;
const ROW_HEIGHT: f32 = 24.0;
const ROWS_PER_PAGE: usize = 26;

pub fn summary_pages(
    title: &str,
    facts: &[(String, String)],
    table: &PlateTable,
) -> Result<Vec<grana_graphics::vector::Page>, String> {
    if table.headers.is_empty() {
        return Ok(Vec::new());
    }
    let widths = (0..table.headers.len())
        .map(|column| {
            let longest = std::iter::once(table.headers[column].chars().count())
                .chain(
                    table
                        .rows
                        .iter()
                        .filter_map(|row| row.get(column).map(|cell| cell.chars().count())),
                )
                .max()
                .unwrap_or(1);
            ((longest as f32) * 7.2 + 24.0).clamp(72.0, 420.0)
        })
        .collect::<Vec<_>>();
    let available = PAGE_WIDTH as f32 - 2.0 * PAGE_MARGIN;
    let mut chunks = Vec::<Vec<usize>>::new();
    for column in 0..table.headers.len() {
        let fits = chunks.last().is_some_and(|chunk| {
            chunk.iter().map(|index| widths[*index]).sum::<f32>() + widths[column] <= available
        });
        match fits {
            true => chunks.last_mut().expect("a chunk exists").push(column),
            false => chunks.push(vec![column]),
        }
    }
    let row_chunks = if table.rows.is_empty() {
        vec![(0usize, 0usize)]
    } else {
        table
            .rows
            .chunks(ROWS_PER_PAGE)
            .enumerate()
            .map(|(index, chunk)| (index * ROWS_PER_PAGE, index * ROWS_PER_PAGE + chunk.len()))
            .collect()
    };
    let mut pages = Vec::new();
    let theme = Theme::dark();
    let palette = theme.palette;
    for (chunk_index, columns) in chunks.iter().enumerate() {
        for (row_index, (start, end)) in row_chunks.iter().enumerate() {
            let rows = &table.rows[*start..*end];
            let facts_height = match chunk_index == 0 && row_index == 0 {
                true => facts.len() as f32 * FACT_HEIGHT,
                false => 0.0,
            };
            let table_height = TABLE_HEADER_HEIGHT + rows.len() as f32 * ROW_HEIGHT;
            let height = (2.0 * PAGE_MARGIN + TITLE_HEIGHT + facts_height + 12.0 + table_height)
                .ceil() as u32;
            let size = Vec2::new(PAGE_WIDTH as f32, height as f32);
            let full = Rect::from_min_size(Vec2::ZERO, size);
            let mut recorder = Recorder::new(theme);
            let marks = recorder.marks(size, |painter: &mut Painter| {
                painter.rect(full, Corners::ZERO, palette.surface_dim());
                let mut top = PAGE_MARGIN;
                painter.text_in(
                    Rect::from_min_size(
                        Vec2::new(PAGE_MARGIN, top),
                        Vec2::new(available, TITLE_HEIGHT - 6.0),
                    ),
                    title,
                    TextStyle::new(TypeStyle::new(26.0, 600.0, 34.0), palette.on_surface())
                        .truncating(),
                    Align::Start,
                );
                top += TITLE_HEIGHT;
                if chunk_index == 0 && row_index == 0 {
                    let style = TextStyle::new(
                        TypeStyle::new(13.0, 450.0, 18.0),
                        palette.on_surface_variant(),
                    )
                    .truncating();
                    for (label, value) in facts {
                        painter.text_in(
                            Rect::from_min_size(
                                Vec2::new(PAGE_MARGIN, top),
                                Vec2::new(available, FACT_HEIGHT),
                            ),
                            &format!("{label}: {value}"),
                            style,
                            Align::Start,
                        );
                        top += FACT_HEIGHT;
                    }
                }
                top += 12.0;
                let header_style = TextStyle::new(
                    TypeStyle::new(11.5, 600.0, 16.0),
                    palette.on_surface_variant(),
                )
                .truncating();
                let cell_style =
                    TextStyle::new(TypeStyle::new(11.5, 400.0, 16.0), palette.on_surface())
                        .truncating();
                let mut left = PAGE_MARGIN;
                for column in columns {
                    let width = widths[*column];
                    let rect = Rect::from_min_size(
                        Vec2::new(left, top),
                        Vec2::new(width - 10.0, TABLE_HEADER_HEIGHT - 8.0),
                    );
                    painter.text_in(rect, &table.headers[*column], header_style, Align::Start);
                    left += width;
                }
                let line_y = top + TABLE_HEADER_HEIGHT - 4.0;
                painter.segment(
                    Vec2::new(PAGE_MARGIN, line_y),
                    Vec2::new(PAGE_WIDTH as f32 - PAGE_MARGIN, line_y),
                    1.0,
                    palette.outline_variant(),
                );
                top += TABLE_HEADER_HEIGHT;
                for (row_index, row) in rows.iter().enumerate() {
                    if row_index % 2 == 0 {
                        painter.rect(
                            Rect::from_min_size(
                                Vec2::new(PAGE_MARGIN - 8.0, top - 2.0),
                                Vec2::new(available + 16.0, ROW_HEIGHT),
                            ),
                            Corners::all(3.0),
                            palette.surface_container_low(),
                        );
                    }
                    let mut left = PAGE_MARGIN;
                    for column in columns {
                        let width = widths[*column];
                        let value = row[*column].as_str();
                        let rect = Rect::from_min_size(
                            Vec2::new(left, top),
                            Vec2::new(width - 10.0, ROW_HEIGHT - 4.0),
                        );
                        painter.text_in(rect, value, cell_style, Align::Start);
                        left += width;
                    }
                    top += ROW_HEIGHT;
                }
            });
            let page = grana_page::canvas([PAGE_WIDTH, height], &marks)
                .map_err(|fault| fault.to_string())?;
            pages.push(page);
        }
    }
    Ok(pages)
}
