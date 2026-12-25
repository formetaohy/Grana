use std::path::{Path, PathBuf};

use grana_base::fault::Fault;
use grana_canvas::{Color, Corners, Mark, Rect};
use grana_chart::Page as Chart;
use grana_graphics::font::{Contour, Curve};
use grana_graphics::vector::{Document, Paint, Rgba, Shape};

use crate::Format;

pub fn write(
    path: &Path,
    format: Format,
    size: [u32; 2],
    marks: &[Mark],
) -> Result<PathBuf, Fault> {
    let page = canvas(size, marks)?;
    write_document(path, format, &Document::of(page))
}

pub fn write_document(path: &Path, format: Format, document: &Document) -> Result<PathBuf, Fault> {
    assert!(
        !document.pages().is_empty(),
        "a vector document holds at least one page"
    );
    let bytes = match format {
        Format::Svg => match document.pages() {
            [_] => grana_graphics::vector::write_svg_document(document).into_bytes(),
            pages => {
                return Err(Fault::SvgPages {
                    path: path.display().to_string(),
                    pages: pages.len(),
                });
            }
        },
        Format::Pdf => grana_graphics::vector::write_pdf(document),
    };
    grana_file::write(path, &bytes).map_err(|error| Fault::Write {
        path: path.display().to_string(),
        detail: error.to_string(),
    })?;
    Ok(path.to_path_buf())
}

pub fn compose(pages: &[Chart]) -> Result<Document, Fault> {
    assert!(
        !pages.is_empty(),
        "a vector document holds at least one page"
    );
    let mut document = Document::new();
    for page in pages {
        let size = page.size();
        let mut canvas = grana_graphics::vector::Page::new(size[0] as f32, size[1] as f32);
        push(&mut canvas, &page.marks())?;
        document.push(canvas);
    }
    Ok(document)
}

pub fn placed(marks: &[Mark], offset: [f32; 2], scale: f32) -> Vec<Mark> {
    assert!(
        scale.is_finite() && scale > 0.0 && offset.iter().all(|value| value.is_finite()),
        "a placed figure carries a finite scale and offset"
    );
    let point = |value: [f32; 2]| [offset[0] + value[0] * scale, offset[1] + value[1] * scale];
    let rect = |value: Rect| {
        Rect::from_min_max(
            grana_canvas::Vec2::from(point(value.min.to_array())),
            grana_canvas::Vec2::from(point(value.max.to_array())),
        )
    };
    let corners = |value: grana_canvas::Corners, bounds: Rect| {
        let resolved = value.resolved(bounds.size());
        grana_canvas::Corners {
            top_left: resolved.top_left * scale,
            top_right: resolved.top_right * scale,
            bottom_right: resolved.bottom_right * scale,
            bottom_left: resolved.bottom_left * scale,
        }
    };
    marks
        .iter()
        .map(|mark| match mark {
            Mark::Rect {
                rect: bounds,
                corners: shape,
                color,
                clip,
            } => Mark::Rect {
                rect: rect(*bounds),
                corners: corners(*shape, *bounds),
                color: *color,
                clip: rect(*clip),
            },
            Mark::Gradient {
                rect: bounds,
                corners: shape,
                top,
                bottom,
                clip,
            } => Mark::Gradient {
                rect: rect(*bounds),
                corners: corners(*shape, *bounds),
                top: *top,
                bottom: *bottom,
                clip: rect(*clip),
            },
            Mark::Border {
                rect: bounds,
                corners: shape,
                width,
                color,
                clip,
            } => Mark::Border {
                rect: rect(*bounds),
                corners: corners(*shape, *bounds),
                width: width * scale,
                color: *color,
                clip: rect(*clip),
            },
            Mark::Triangle {
                corners: points,
                color,
                clip,
            } => Mark::Triangle {
                corners: points.map(point),
                color: *color,
                clip: rect(*clip),
            },
            Mark::Segment {
                from,
                to,
                width,
                start,
                end,
                clip,
            } => Mark::Segment {
                from: point(*from),
                to: point(*to),
                width: width * scale,
                start: *start,
                end: *end,
                clip: rect(*clip),
            },
            Mark::Arc {
                center,
                radius,
                width,
                start,
                sweep,
                color,
                clip,
            } => Mark::Arc {
                center: point(*center),
                radius: radius * scale,
                width: width * scale,
                start: *start,
                sweep: *sweep,
                color: *color,
                clip: rect(*clip),
            },
            Mark::Outline {
                contours,
                color,
                clip,
            } => Mark::Outline {
                contours: contours
                    .iter()
                    .map(|contour| {
                        let mut placed = Contour::new(point(contour.start()));
                        for curve in contour.curves() {
                            placed.push(match *curve {
                                Curve::Line(to) => Curve::Line(point(to)),
                                Curve::Quad(control, to) => Curve::Quad(point(control), point(to)),
                                Curve::Cubic(first, second, to) => {
                                    Curve::Cubic(point(first), point(second), point(to))
                                }
                            });
                        }
                        placed
                    })
                    .collect(),
                color: *color,
                clip: rect(*clip),
            },
            Mark::Bitmap {
                rect: bounds,
                bitmap,
                clip,
            } => Mark::Bitmap {
                rect: rect(*bounds),
                bitmap: bitmap.clone(),
                clip: rect(*clip),
            },
        })
        .collect()
}

pub fn canvas(size: [u32; 2], marks: &[Mark]) -> Result<grana_graphics::vector::Page, Fault> {
    if size[0] == 0 || size[1] == 0 {
        return Err(Fault::VectorPoint);
    }
    let mut page = grana_graphics::vector::Page::new(size[0] as f32, size[1] as f32);
    push(&mut page, marks)?;
    Ok(page)
}

pub fn push(page: &mut grana_graphics::vector::Page, marks: &[Mark]) -> Result<(), Fault> {
    let mut index = 0usize;
    while index < marks.len() {
        match &marks[index] {
            Mark::Triangle { color, clip, .. } => {
                let mut contours = Vec::new();
                let mut next = index;
                while let Some(Mark::Triangle {
                    corners,
                    color: other,
                    clip: other_clip,
                }) = marks.get(next)
                {
                    if other != color || other_clip != clip {
                        break;
                    }
                    contours.push(triangle(corners));
                    next += 1;
                }
                let shape =
                    Shape::new(contours, Paint::Fill(to_rgba(*color))).clipped(to_clip(*clip));
                page.push(shape);
                index = next;
            }
            Mark::Segment {
                from,
                to,
                width,
                start,
                end,
                clip,
            } if start == end => {
                let mut contours = Vec::new();
                let mut current: Option<Contour> = None;
                let mut next = index;
                while let Some(Mark::Segment {
                    from: other_from,
                    to: other_to,
                    width: other_width,
                    start: other_start,
                    end: other_end,
                    clip: other_clip,
                }) = marks.get(next)
                {
                    if other_width != width
                        || other_start != start
                        || other_end != end
                        || other_clip != clip
                    {
                        break;
                    }
                    if other_from != other_to {
                        if current
                            .as_ref()
                            .is_some_and(|contour| contour.end() == *other_from)
                        {
                            current
                                .as_mut()
                                .expect("a continuing contour exists")
                                .push(Curve::Line(*other_to));
                        } else {
                            if let Some(contour) = current.take() {
                                contours.push(contour);
                            }
                            let mut contour = Contour::new(*other_from);
                            contour.push(Curve::Line(*other_to));
                            current = Some(contour);
                        }
                    }
                    next += 1;
                }
                if let Some(contour) = current {
                    contours.push(contour);
                }
                let shape = Shape::new(
                    contours,
                    Paint::Stroke {
                        width: *width,
                        color: to_rgba(*start),
                        cap: grana_graphics::vector::Cap::Round,
                    },
                )
                .clipped(to_clip(*clip));
                page.push(shape);
                index = next;
            }
            mark => {
                push_one(page, mark)?;
                index += 1;
            }
        }
    }
    Ok(())
}

fn push_one(page: &mut grana_graphics::vector::Page, mark: &Mark) -> Result<(), Fault> {
    match *mark {
        Mark::Rect {
            rect,
            corners,
            color,
            clip,
        } => {
            let shape = Shape::new(
                grana_graphics::vector::rounded_rect(to_rect(rect), to_radii(corners, rect)),
                Paint::Fill(to_rgba(color)),
            )
            .clipped(to_clip(clip));
            page.push(shape);
        }
        Mark::Gradient {
            rect,
            corners,
            top,
            bottom,
            clip,
        } => {
            let shape = Shape::new(
                grana_graphics::vector::rounded_rect(to_rect(rect), to_radii(corners, rect)),
                Paint::Gradient(to_rgba(top), to_rgba(bottom)),
            )
            .clipped(to_clip(clip));
            page.push(shape);
        }
        Mark::Border {
            rect,
            corners,
            width,
            color,
            clip,
        } => {
            let inset = 0.5 * width;
            let inner = rect.shrink(inset);
            let mut radii = to_radii(corners, rect);
            for value in &mut radii {
                *value = (*value - inset).max(0.0);
            }
            let shape = Shape::new(
                grana_graphics::vector::rounded_rect(to_rect(inner), radii),
                Paint::Stroke {
                    width,
                    color: to_rgba(color),
                    cap: grana_graphics::vector::Cap::Round,
                },
            )
            .clipped(to_clip(clip));
            page.push(shape);
        }
        Mark::Triangle {
            corners,
            color,
            clip,
        } => {
            let shape = Shape::new(vec![triangle(&corners)], Paint::Fill(to_rgba(color)))
                .clipped(to_clip(clip));
            page.push(shape);
        }
        Mark::Segment {
            from,
            to,
            width,
            start,
            end,
            clip,
        } => {
            let pieces = if start == end { 1 } else { 8 };
            for index in 0..pieces {
                let begin = interpolate(from, to, index as f32 / pieces as f32);
                let finish = interpolate(from, to, (index + 1) as f32 / pieces as f32);
                let color = start.lerp(end, (index as f32 + 0.5) / pieces as f32);
                let shape = Shape::new(
                    grana_graphics::vector::segment(begin, finish),
                    Paint::Stroke {
                        width,
                        color: to_rgba(color),
                        cap: grana_graphics::vector::Cap::Round,
                    },
                )
                .clipped(to_clip(clip));
                page.push(shape);
            }
        }
        Mark::Arc {
            center,
            radius,
            width,
            start,
            sweep,
            color,
            clip,
        } => {
            let shape = Shape::new(
                grana_graphics::vector::arc(center, radius, start, sweep),
                Paint::Stroke {
                    width,
                    color: to_rgba(color),
                    cap: grana_graphics::vector::Cap::Butt,
                },
            )
            .clipped(to_clip(clip));
            page.push(shape);
        }
        Mark::Outline {
            ref contours,
            color,
            clip,
        } => {
            let shape =
                Shape::new(contours.clone(), Paint::Fill(to_rgba(color))).clipped(to_clip(clip));
            page.push(shape);
        }
        Mark::Bitmap { .. } => {
            return Err(Fault::VectorRaster);
        }
    }
    Ok(())
}

fn to_rect(rect: Rect) -> grana_graphics::vector::Rect {
    grana_graphics::vector::Rect::new(rect.min.to_array(), rect.max.to_array())
}

fn to_clip(rect: Rect) -> Option<grana_graphics::vector::Rect> {
    (!rect.is_empty()).then(|| to_rect(rect))
}

fn to_radii(corners: Corners, rect: Rect) -> [f32; 4] {
    let resolved = corners.resolved(rect.size());
    [
        resolved.top_left,
        resolved.top_right,
        resolved.bottom_right,
        resolved.bottom_left,
    ]
}

fn to_rgba(color: Color) -> Rgba {
    Rgba::new(color.red, color.green, color.blue, color.alpha)
}

fn triangle(corners: &[[f32; 2]; 3]) -> Contour {
    let mut contour = Contour::new(corners[0]);
    contour.push(Curve::Line(corners[1]));
    contour.push(Curve::Line(corners[2]));
    contour
}

fn interpolate(from: [f32; 2], to: [f32; 2], t: f32) -> [f32; 2] {
    [
        from[0] + (to[0] - from[0]) * t,
        from[1] + (to[1] - from[1]) * t,
    ]
}
