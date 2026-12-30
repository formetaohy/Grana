use std::sync::Arc;

use grana_base::fault::Fault;
use grana_core::srgb_to_linear;
use grana_graphics::font::{Contour, Curve};
use grana_graphics::vector::{Cap, Page, Paint, Rgba, Shape};
use grana_graphics::{Bitmap, Overlay};
use grana_image::{Image, Shapes};

use crate::app::workspace::Workspace;

struct Plane {
    size: [u32; 2],
    min: [f64; 2],
    span: [f64; 2],
    corners: [[f32; 3]; 4],
}

impl Plane {
    fn of(image: &Image) -> Result<Self, Fault> {
        let pyramid = image.pyramid();
        let level = pyramid.level(0);
        let basis = level.basis();
        let columns = [basis.column(0), basis.column(1), basis.column(2)];
        let placement = pyramid.placement();
        let mut shift = [0.0f32; 3];
        for component in 0..3 {
            shift[component] = placement[component]
                + 0.5 * (columns[0][component] + columns[1][component] + columns[2][component]);
        }
        let (low, high) = level.bounds();
        let min = [f64::from(low[0] + shift[0]), f64::from(low[1] + shift[1])];
        let max = [f64::from(high[0] + shift[0]), f64::from(high[1] + shift[1])];
        let span = [max[0] - min[0], max[1] - min[1]];
        if !span.iter().all(|value| value.is_finite() && *value > 0.0) {
            return Err(Fault::external(
                "the image frame cannot hold a SpatialData overlay".to_string(),
            ));
        }
        let extent = level.extent();
        let longest = f64::from(extent.x().max(extent.y()));
        let scale = longest.clamp(256.0, 2048.0) / span[0].max(span[1]);
        let width = (span[0] * scale).round().max(1.0) as u32;
        let height = (span[1] * scale).round().max(1.0) as u32;
        let corners = [
            [low[0], low[1], 0.0],
            [high[0], low[1], 0.0],
            [high[0], high[1], 0.0],
            [low[0], high[1], 0.0],
        ];
        Ok(Self {
            size: [width, height],
            min,
            span,
            corners,
        })
    }

    fn pixel(&self, point: [f64; 2]) -> [f32; 2] {
        [
            ((point[0] - self.min[0]) / self.span[0] * f64::from(self.size[0])) as f32,
            ((point[1] - self.min[1]) / self.span[1] * f64::from(self.size[1])) as f32,
        ]
    }
}

fn mask(bitmap: &grana_graphics::Raster) -> Bitmap {
    let size = bitmap.size();
    let mut pixels = Vec::with_capacity(size[0] as usize * size[1] as usize * 4);
    for pixel in bitmap.pixels().as_chunks::<4>().0 {
        let value = pixel[3];
        pixels.extend_from_slice(&[value, value, value, 255]);
    }
    Bitmap::new(size, Arc::from(pixels))
}

fn ellipse(center: [f32; 2], radii: [f32; 2]) -> Contour {
    const KAPPA: f32 = 0.552_284_8;
    let [cx, cy] = center;
    let [rx, ry] = radii;
    let kx = rx * KAPPA;
    let ky = ry * KAPPA;
    let mut contour = Contour::new([cx + rx, cy]);
    contour.push(Curve::Cubic(
        [cx + rx, cy + ky],
        [cx + kx, cy + ry],
        [cx, cy + ry],
    ));
    contour.push(Curve::Cubic(
        [cx - kx, cy + ry],
        [cx - rx, cy + ky],
        [cx - rx, cy],
    ));
    contour.push(Curve::Cubic(
        [cx - rx, cy - ky],
        [cx - kx, cy - ry],
        [cx, cy - ry],
    ));
    contour.push(Curve::Cubic(
        [cx + kx, cy - ry],
        [cx + rx, cy - ky],
        [cx + rx, cy],
    ));
    contour
}

fn ring(plane: &Plane, points: &[[f64; 2]]) -> Option<Contour> {
    let mut mapped = points
        .iter()
        .map(|point| plane.pixel(*point))
        .collect::<Vec<_>>();
    if mapped.len() > 1 && mapped.first() == mapped.last() {
        mapped.pop();
    }
    if mapped.len() < 3 || !mapped.iter().flatten().all(|value| value.is_finite()) {
        return None;
    }
    let first = mapped[0];
    let mut contour = Contour::new(first);
    for point in &mapped[1..] {
        contour.push(Curve::Line(*point));
    }
    contour.push(Curve::Line(first));
    Some(contour)
}

fn shapes_overlay(shapes: &Shapes, plane: &Plane) -> Result<Overlay, Fault> {
    let [width, height] = plane.size;
    let mut page = Page::new(width as f32, height as f32);
    let stroke = (width.max(height) as f32 / 512.0).clamp(1.0, 3.5);
    let outline = Paint::Stroke {
        width: stroke,
        color: Rgba::new(1.0, 1.0, 1.0, 0.95),
        cap: Cap::Round,
    };
    for index in 0..shapes.len() {
        match shapes.shape(index) {
            grana_image::ShapeRef::Circle { center, radii } => {
                let [rx, ry] = radii;
                if !center.iter().all(|value| value.is_finite())
                    || !(rx.is_finite() && ry.is_finite())
                    || rx <= 0.0
                    || ry <= 0.0
                {
                    continue;
                }
                let center = plane.pixel(center);
                let radii = [
                    (rx / plane.span[0] * f64::from(width)) as f32,
                    (ry / plane.span[1] * f64::from(height)) as f32,
                ];
                let contour = ellipse(center, radii);
                page.push(Shape::new(
                    vec![contour.clone()],
                    Paint::Fill(Rgba::new(1.0, 1.0, 1.0, 0.5)),
                ));
                page.push(Shape::new(vec![contour], outline));
            }
            grana_image::ShapeRef::Polygon { polygon, .. } => {
                let contours = polygon
                    .parts()
                    .iter()
                    .flat_map(|part| part.iter().filter_map(|points| ring(plane, points)))
                    .collect::<Vec<_>>();
                if contours.is_empty() {
                    continue;
                }
                page.push(Shape::new(
                    contours.clone(),
                    Paint::Fill(Rgba::new(1.0, 1.0, 1.0, 0.16)),
                ));
                page.push(Shape::new(contours, outline));
            }
        }
    }
    let raster =
        grana_page::rasterize(&page).map_err(|error| Fault::external(error.to_string()))?;
    Ok(Overlay::new(
        mask(&raster),
        plane.corners,
        srgb_to_linear([0.2, 1.0, 0.55]),
        0.9,
    ))
}

fn points_overlay(positions: &[[f64; 3]], plane: &Plane) -> Overlay {
    let [width, height] = plane.size;
    let [columns, rows] = [width as usize, height as usize];
    let mut density = vec![0.0f32; columns * rows];
    let scale_x = width as f64 / plane.span[0];
    let scale_y = height as f64 / plane.span[1];
    for point in positions {
        let fx = (point[0] - plane.min[0]) * scale_x - 0.5;
        let fy = (point[1] - plane.min[1]) * scale_y - 0.5;
        if !(fx.is_finite() && fy.is_finite())
            || fx < -1.0
            || fy < -1.0
            || fx > f64::from(width)
            || fy > f64::from(height)
        {
            continue;
        }
        let x0 = fx.floor();
        let y0 = fy.floor();
        let wx = (fx - x0) as f32;
        let wy = (fy - y0) as f32;
        let x0 = x0 as isize;
        let y0 = y0 as isize;
        for (dx, dy, weight) in [
            (0, 0, (1.0 - wx) * (1.0 - wy)),
            (1, 0, wx * (1.0 - wy)),
            (0, 1, (1.0 - wx) * wy),
            (1, 1, wx * wy),
        ] {
            let x = x0 + dx;
            let y = y0 + dy;
            if x >= 0 && y >= 0 && x < columns as isize && y < rows as isize {
                density[y as usize * columns + x as usize] += weight;
            }
        }
    }
    let peak = density.iter().copied().fold(0.0f32, f32::max);
    let scale = if peak > 0.0 { peak.ln_1p() } else { 1.0 };
    let mut pixels = vec![0u8; columns * rows * 4];
    for (slot, value) in pixels.as_chunks_mut::<4>().0.iter_mut().zip(density) {
        let shade = ((value.ln_1p() / scale).sqrt() * 255.0).round() as u8;
        *slot = [shade, shade, shade, 255];
    }
    Overlay::new(
        Bitmap::new([width, height], Arc::from(pixels)),
        plane.corners,
        srgb_to_linear([1.0, 0.45, 0.85]),
        0.95,
    )
}

pub(crate) fn install(
    workspace: &mut Workspace,
    shapes: Option<&str>,
    points: Option<&str>,
) -> Result<(), Fault> {
    if shapes.is_none() && points.is_none() {
        return Ok(());
    }
    let image = workspace
        .image()
        .ok_or_else(|| Fault::external("no dataset is open".to_string()))?;
    let spatial = image
        .is_spatial()
        .map_err(|error| Fault::external(error.to_string()))?;
    if !spatial {
        return Err(Fault::external(
            "--shapes and --points render SpatialData elements and need a SpatialData store"
                .to_string(),
        ));
    }
    let plane = Plane::of(&image)?;
    let mut overlays = Vec::new();
    if let Some(name) = shapes {
        let element = image
            .spatial_shapes(name)
            .map_err(|error| Fault::external(error.to_string()))?;
        overlays.push(shapes_overlay(&element, &plane)?);
    }
    if let Some(name) = points {
        let positions = image
            .spatial_points(name)
            .map_err(|error| Fault::external(error.to_string()))?;
        overlays.push(points_overlay(&positions, &plane));
    }
    let scene = workspace
        .scene_mut()
        .ok_or_else(|| Fault::external("no dataset is open".to_string()))?;
    for overlay in overlays {
        scene.overlays.push(overlay);
    }
    Ok(())
}
