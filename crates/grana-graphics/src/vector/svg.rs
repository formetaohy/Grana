use std::fmt::Write as _;

use crate::font::{Contour, Curve};

use crate::vector::base64;
use crate::vector::document::{Cap, Document, Item, Page, Paint, Picture, Rect, Rgba};
use crate::vector::number::{byte, text};

pub fn write(page: &Page) -> String {
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n{}",
        write_page(page, "", &[])
    )
}

pub fn write_document(document: &Document) -> String {
    let [page] = document.pages() else {
        panic!("an SVG document holds exactly one page");
    };
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n{}",
        write_page(page, "", document.metadata())
    )
}

pub fn write_inline(page: &Page, namespace: &str) -> String {
    write_page(page, namespace, &[])
}

fn write_page(page: &Page, namespace: &str, metadata: &[(String, String)]) -> String {
    let width = text(page.width());
    let height = text(page.height());
    let mut svg = String::new();
    let _ = writeln!(
        svg,
        "<svg xmlns=\"http://www.w3.org/2000/svg\" xmlns:xlink=\"http://www.w3.org/1999/xlink\" width=\"{width}pt\" height=\"{height}pt\" viewBox=\"0 0 {width} {height}\">"
    );
    for (key, value) in metadata {
        let _ = writeln!(
            svg,
            "<metadata id=\"{}\">{}</metadata>",
            xml(key),
            xml(value)
        );
    }
    let clips = clips(page);
    let gradients = gradients(page);
    if !clips.is_empty() || !gradients.is_empty() {
        svg.push_str("<defs>\n");
        for (index, clip) in clips.iter().enumerate() {
            let _ = writeln!(
                svg,
                "<clipPath id=\"{namespace}clip{index}\"><rect x=\"{}\" y=\"{}\" width=\"{}\" height=\"{}\"/></clipPath>",
                text(clip.min[0]),
                text(clip.min[1]),
                text(clip.width()),
                text(clip.height())
            );
        }
        for (index, (top, bottom)) in gradients.iter().enumerate() {
            let _ = writeln!(
                svg,
                "<linearGradient id=\"{namespace}grad{index}\" x1=\"0\" y1=\"0\" x2=\"0\" y2=\"1\"><stop offset=\"0\" stop-color=\"{}\" stop-opacity=\"{}\"/><stop offset=\"1\" stop-color=\"{}\" stop-opacity=\"{}\"/></linearGradient>",
                hex(*top),
                text(top.alpha),
                hex(*bottom),
                text(bottom.alpha)
            );
        }
        svg.push_str("</defs>\n");
    }
    for item in page.items() {
        let shape = match item {
            Item::Picture(picture) => {
                picture_element(&mut svg, picture, page.size());
                continue;
            }
            Item::Shape(shape) => shape,
        };
        let clip = shape.clip.map(|clip| {
            clips
                .iter()
                .position(|candidate| *candidate == clip)
                .expect("the clip is declared")
        });
        if let Some(index) = clip {
            let _ = writeln!(svg, "<g clip-path=\"url(#{namespace}clip{index})\">");
        }
        let data = path(&shape.contours);
        match shape.paint {
            Paint::Fill(color) => {
                let _ = writeln!(
                    svg,
                    "<path d=\"{data}\" fill=\"{}\" fill-opacity=\"{}\"/>",
                    hex(color),
                    text(color.alpha)
                );
            }
            Paint::Gradient(top, bottom) => {
                let index = gradients
                    .iter()
                    .position(|candidate| *candidate == (top, bottom))
                    .expect("the gradient is declared");
                let _ = writeln!(
                    svg,
                    "<path d=\"{data}\" fill=\"url(#{namespace}grad{index})\"/>"
                );
            }
            Paint::Stroke { width, color, cap } => {
                let _ = writeln!(
                    svg,
                    "<path d=\"{data}\" fill=\"none\" stroke=\"{}\" stroke-opacity=\"{}\" stroke-width=\"{}\" stroke-linecap=\"{}\" stroke-linejoin=\"round\"/>",
                    hex(color),
                    text(color.alpha),
                    text(width),
                    match cap {
                        Cap::Butt => "butt",
                        Cap::Round => "round",
                    }
                );
            }
        }
        if clip.is_some() {
            svg.push_str("</g>\n");
        }
    }
    svg.push_str("</svg>\n");
    svg
}

fn picture_element(svg: &mut String, picture: &Picture, size: [f32; 2]) {
    let [image_width, image_height] = picture.image.size();
    let raster = crate::Raster::new(image_width, image_height, picture.image.pixels().to_vec());
    let png = crate::encode(&raster).expect("a vector picture encodes as a PNG");
    let rect = if picture.covers(size) {
        Rect::new([0.0, 0.0], size)
    } else {
        picture.rect
    };
    let _ = writeln!(
        svg,
        "<image x=\"{}\" y=\"{}\" width=\"{}\" height=\"{}\" preserveAspectRatio=\"none\" xlink:href=\"data:image/png;base64,{}\"/>",
        text(rect.min[0]),
        text(rect.min[1]),
        text(rect.width()),
        text(rect.height()),
        base64::encode(&png)
    );
}

fn clips(page: &Page) -> Vec<Rect> {
    let mut clips = Vec::new();
    for shape in page.shapes() {
        if let Some(clip) = shape.clip
            && !clips.contains(&clip)
        {
            clips.push(clip);
        }
    }
    clips
}

fn gradients(page: &Page) -> Vec<(Rgba, Rgba)> {
    let mut gradients = Vec::new();
    for shape in page.shapes() {
        if let Paint::Gradient(top, bottom) = shape.paint
            && !gradients.contains(&(top, bottom))
        {
            gradients.push((top, bottom));
        }
    }
    gradients
}

fn path(contours: &[Contour]) -> String {
    let mut data = String::new();
    for contour in contours {
        let _ = write!(
            data,
            "M {} {} ",
            text(contour.start()[0]),
            text(contour.start()[1])
        );
        for curve in contour.curves() {
            match *curve {
                Curve::Line(to) => {
                    let _ = write!(data, "L {} {} ", text(to[0]), text(to[1]));
                }
                Curve::Quad(control, to) => {
                    let _ = write!(
                        data,
                        "Q {} {} {} {} ",
                        text(control[0]),
                        text(control[1]),
                        text(to[0]),
                        text(to[1])
                    );
                }
                Curve::Cubic(first, second, to) => {
                    let _ = write!(
                        data,
                        "C {} {} {} {} {} {} ",
                        text(first[0]),
                        text(first[1]),
                        text(second[0]),
                        text(second[1]),
                        text(to[0]),
                        text(to[1])
                    );
                }
            }
        }
        data.push_str(if contour.closed() { "Z " } else { "" });
    }
    data.trim_end().to_string()
}

fn hex(color: Rgba) -> String {
    format!(
        "#{:02x}{:02x}{:02x}",
        byte(color.red),
        byte(color.green),
        byte(color.blue)
    )
}

fn xml(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len());
    for character in text.chars() {
        match character {
            '&' => escaped.push_str("&amp;"),
            '<' => escaped.push_str("&lt;"),
            '>' => escaped.push_str("&gt;"),
            '"' => escaped.push_str("&quot;"),
            '\'' => escaped.push_str("&apos;"),
            other => escaped.push(other),
        }
    }
    escaped
}
