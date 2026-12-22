use grana_canvas::{Align, Color, Corners, Level, Painter, Recorder, Rect, TextStyle, Theme, Vec2};
use grana_graphics::vector::{Image, Picture};

use crate::record::Recorded;

const PANEL: f32 = 512.0;
const MARGIN: f32 = 24.0;
const GUTTER: f32 = 16.0;

pub(crate) struct Plate {
    size: [f32; 2],
    panels: Vec<Rect>,
}

impl Plate {
    pub(crate) fn of(recorded: &[&Recorded]) -> Self {
        assert!(
            !recorded.is_empty(),
            "a plate lays out at least one captured panel"
        );
        let single = recorded.len() == 1;
        let widest = recorded
            .iter()
            .map(|page| page.size()[0] as f32)
            .fold(0.0, f32::max);
        let scale = if single {
            1.0
        } else {
            (PANEL / widest).min(1.0)
        };
        let sizes = recorded
            .iter()
            .map(|page| {
                let [width, height] = page.size();
                [width as f32 * scale, height as f32 * scale]
            })
            .collect::<Vec<_>>();
        let columns = if single {
            1
        } else {
            (recorded.len() as f32).sqrt().ceil() as usize
        };
        let column = sizes.iter().map(|size| size[0]).fold(0.0, f32::max);
        let rows = recorded.len().div_ceil(columns);
        let heights = (0..rows)
            .map(|row| {
                sizes[row * columns..((row + 1) * columns).min(sizes.len())]
                    .iter()
                    .map(|size| size[1])
                    .fold(0.0, f32::max)
            })
            .collect::<Vec<_>>();
        let (margin, gutter) = if single { (0.0, 0.0) } else { (MARGIN, GUTTER) };
        let width = 2.0 * margin + columns as f32 * column + (columns - 1) as f32 * gutter;
        let height = 2.0 * margin + heights.iter().sum::<f32>() + (rows - 1) as f32 * gutter;
        let mut panels = Vec::with_capacity(recorded.len());
        let mut top = margin;
        for (index, size) in sizes.iter().enumerate() {
            if index > 0 && index % columns == 0 {
                top += heights[index / columns - 1] + gutter;
            }
            let column_index = index % columns;
            let row_height = heights[index / columns];
            let left = margin + column_index as f32 * (column + gutter);
            panels.push(Rect::from_min_size(
                Vec2::new(
                    left + (column - size[0]) * 0.5,
                    top + (row_height - size[1]) * 0.5,
                ),
                Vec2::new(size[0], size[1]),
            ));
        }
        Self {
            size: [width, height],
            panels,
        }
    }

    pub(crate) fn page(
        &self,
        recorded: &[&Recorded],
    ) -> Result<grana_graphics::vector::Page, grana_base::fault::Fault> {
        let mut page = grana_graphics::vector::Page::new(self.size[0], self.size[1]);
        for (entry, panel) in recorded.iter().zip(&self.panels) {
            let raster = entry.raster()?;
            let rect =
                grana_graphics::vector::Rect::new(panel.min.to_array(), panel.max.to_array());
            page.push_picture(Picture::new(
                Image::new(raster.size(), raster.pixels().to_vec()),
                rect,
            ));
        }
        let mut recorder = Recorder::new(Theme::dark());
        let theme = *recorder.theme();
        let marks = recorder.marks(
            Vec2::new(self.size[0], self.size[1]),
            |painter: &mut Painter| {
                for (entry, panel) in recorded.iter().zip(&self.panels) {
                    if entry.title().is_empty() {
                        continue;
                    }
                    caption(painter, &theme, *panel, entry.title(), entry.detail());
                }
            },
        );
        crate::document::push(&mut page, &marks)?;
        Ok(page)
    }
}

fn caption(painter: &mut Painter, theme: &Theme, rect: Rect, title: &str, detail: &str) {
    let palette = theme.palette;
    let band = (rect.height() * 0.24).clamp(56.0, 168.0).min(rect.height());
    let band_rect = Rect::from_min_size(
        Vec2::new(rect.min.x, rect.max.y - band),
        Vec2::new(rect.width(), band),
    );
    painter.gradient(
        band_rect,
        Corners::ZERO,
        Color::TRANSPARENT,
        palette.surface_dim().with_alpha(0.84),
    );
    let inset = (rect.width() * 0.017).clamp(12.0, 24.0);
    let width = (rect.width() - 2.0 * inset).max(1.0);
    let title_style = TextStyle::new(theme.font(Level::Title), palette.on_surface()).truncating();
    let detail_style =
        TextStyle::new(theme.font(Level::Label), palette.on_surface_variant()).truncating();
    let top = rect.max.y - band + 10.0;
    painter.text_in(
        Rect::from_min_size(Vec2::new(rect.min.x + inset, top), Vec2::new(width, 24.0)),
        title,
        title_style,
        Align::Start,
    );
    if !detail.is_empty() {
        painter.text_in(
            Rect::from_min_size(
                Vec2::new(rect.min.x + inset, top + 26.0),
                Vec2::new(width, 18.0),
            ),
            detail,
            detail_style,
            Align::Start,
        );
    }
}
