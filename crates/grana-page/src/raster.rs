use std::collections::HashMap;
use std::path::{Path, PathBuf};

use grana_base::fault::Fault;
use grana_graphics::font::{Contour, Curve};
use grana_graphics::vector::{Cap, Item, Page, Paint, Picture, Rgba, Shape};
use tiny_skia::{
    Color as SkiaColor, FillRule, FilterQuality, GradientStop, LineCap as SkiaCap, LineJoin,
    LinearGradient, Mask, Path as SkiaPath, PathBuilder, Pixmap, PixmapPaint, Point, Shader,
    SpreadMode, Stroke, Transform,
};

pub fn rasterize(page: &Page) -> Result<grana_graphics::Raster, Fault> {
    let [width, height] = page.size();
    let width = width.round().max(1.0) as u32;
    let height = height.round().max(1.0) as u32;
    let mut pixmap = Pixmap::new(width, height).ok_or_else(|| {
        Fault::external(format!(
            "a raster of {width} x {height} pixels could not be allocated"
        ))
    })?;
    let mut clips = HashMap::<[u32; 4], Mask>::new();
    for item in page.items() {
        match item {
            Item::Picture(picture) => draw_picture(&mut pixmap, picture),
            Item::Shape(shape) => {
                let mut mask = None;
                if let Some(clip) = shape.clip {
                    let key =
                        [clip.min[0], clip.min[1], clip.max[0], clip.max[1]].map(f32::to_bits);
                    let held = clips
                        .entry(key)
                        .or_insert_with(|| clip_mask(width, height, clip));
                    mask = Some(held);
                }
                draw_shape(&mut pixmap, shape, mask.as_deref());
            }
        }
    }
    let mut pixels = Vec::with_capacity(width as usize * height as usize * 4);
    for pixel in pixmap.pixels() {
        let alpha = pixel.alpha();
        if alpha == 0 {
            pixels.extend_from_slice(&[0, 0, 0, 0]);
        } else {
            let demultiply = |value: u8| -> u8 {
                ((u32::from(value) * 255 + u32::from(alpha) / 2) / u32::from(alpha)).min(255) as u8
            };
            pixels.extend_from_slice(&[
                demultiply(pixel.red()),
                demultiply(pixel.green()),
                demultiply(pixel.blue()),
                alpha,
            ]);
        }
    }
    Ok(grana_graphics::Raster::new(width, height, pixels))
}

pub fn write(path: &Path, page: &Page) -> Result<PathBuf, Fault> {
    let raster = rasterize(page)?;
    grana_graphics::write(path, &raster).map_err(|error| Fault::Write {
        path: path.display().to_string(),
        detail: error.to_string(),
    })?;
    Ok(path.to_path_buf())
}

fn clip_mask(width: u32, height: u32, rect: grana_graphics::vector::Rect) -> Mask {
    let mut mask = Mask::new(width, height).expect("a page-sized clip mask exists");
    if let Some(rect) = skia_rect(rect) {
        let path = PathBuilder::from_rect(rect);
        mask.fill_path(&path, FillRule::Winding, false, Transform::identity());
    }
    mask
}

fn draw_picture(pixmap: &mut Pixmap, picture: &Picture) {
    let pixels = picture.image.pixels();
    let [image_width, image_height] = picture.image.size();
    let Some(mut source) = Pixmap::new(image_width, image_height) else {
        return;
    };
    for (slot, pixel) in source
        .data_mut()
        .as_chunks_mut::<4>()
        .0
        .iter_mut()
        .zip(pixels.as_chunks::<4>().0)
    {
        let alpha = u16::from(pixel[3]);
        let multiply = |value: u8| ((u16::from(value) * alpha + 127) / 255) as u8;
        *slot = [
            multiply(pixel[0]),
            multiply(pixel[1]),
            multiply(pixel[2]),
            pixel[3],
        ];
    }
    let rect = picture.rect;
    let width = rect.width();
    let height = rect.height();
    if width <= 0.0 || height <= 0.0 {
        return;
    }
    let transform = Transform::from_row(
        width / image_width as f32,
        0.0,
        0.0,
        height / image_height as f32,
        rect.min[0],
        rect.min[1],
    );
    let paint = PixmapPaint {
        opacity: 1.0,
        quality: FilterQuality::Bilinear,
        ..PixmapPaint::default()
    };
    pixmap.draw_pixmap(0, 0, source.as_ref(), &paint, transform, None);
}

fn draw_shape(pixmap: &mut Pixmap, shape: &Shape, mask: Option<&Mask>) {
    let Some(path) = skia_path(&shape.contours) else {
        return;
    };
    match shape.paint {
        Paint::Fill(color) => {
            let paint = solid_paint(color);
            pixmap.fill_path(
                &path,
                &paint,
                FillRule::Winding,
                Transform::identity(),
                mask,
            );
        }
        Paint::Gradient(top, bottom) => {
            let bounds = path.bounds();
            let start = Point::from_xy(bounds.left(), bounds.top());
            let end = Point::from_xy(bounds.left(), bounds.bottom());
            let shader = LinearGradient::new(
                start,
                end,
                vec![
                    GradientStop::new(0.0, skia_color(top)),
                    GradientStop::new(1.0, skia_color(bottom)),
                ],
                SpreadMode::Pad,
                Transform::identity(),
            );
            if let Some(shader) = shader {
                let paint = tiny_skia::Paint {
                    shader,
                    anti_alias: true,
                    ..tiny_skia::Paint::default()
                };
                pixmap.fill_path(
                    &path,
                    &paint,
                    FillRule::Winding,
                    Transform::identity(),
                    mask,
                );
            }
        }
        Paint::Stroke { width, color, cap } => {
            let paint = tiny_skia::Paint {
                shader: Shader::SolidColor(skia_color(color)),
                anti_alias: true,
                ..tiny_skia::Paint::default()
            };
            let stroke = Stroke {
                width,
                line_cap: match cap {
                    Cap::Round => SkiaCap::Round,
                    Cap::Butt => SkiaCap::Butt,
                },
                line_join: LineJoin::Round,
                ..Stroke::default()
            };
            pixmap.stroke_path(&path, &paint, &stroke, Transform::identity(), mask);
        }
    }
}

fn solid_paint(color: Rgba) -> tiny_skia::Paint<'static> {
    tiny_skia::Paint {
        shader: Shader::SolidColor(skia_color(color)),
        anti_alias: true,
        ..tiny_skia::Paint::default()
    }
}

fn skia_color(color: Rgba) -> SkiaColor {
    SkiaColor::from_rgba(
        color.red.clamp(0.0, 1.0),
        color.green.clamp(0.0, 1.0),
        color.blue.clamp(0.0, 1.0),
        color.alpha.clamp(0.0, 1.0),
    )
    .unwrap_or(SkiaColor::TRANSPARENT)
}

fn skia_rect(rect: grana_graphics::vector::Rect) -> Option<tiny_skia::Rect> {
    tiny_skia::Rect::from_ltrb(rect.min[0], rect.min[1], rect.max[0], rect.max[1])
}

fn skia_path(contours: &[Contour]) -> Option<SkiaPath> {
    let mut builder = PathBuilder::new();
    for contour in contours {
        let start = contour.start();
        builder.move_to(start[0], start[1]);
        for curve in contour.curves() {
            match *curve {
                Curve::Line(to) => builder.line_to(to[0], to[1]),
                Curve::Quad(control, to) => builder.quad_to(control[0], control[1], to[0], to[1]),
                Curve::Cubic(first, second, to) => {
                    builder.cubic_to(first[0], first[1], second[0], second[1], to[0], to[1]);
                }
            }
        }
        if contour.closed() {
            builder.close();
        }
    }
    builder.finish()
}
