use std::path::{Path, PathBuf};

use grana_base::fault::Fault;
use grana_canvas::{Color, Corners, Mark, Rect, Vec2};
use grana_chart::Page;
use grana_graphics::font::{Contour, Curve};

#[derive(Clone)]
pub struct Recorded {
    size: [u32; 2],
    marks: Vec<Mark>,
    image: Option<PathBuf>,
    title: String,
    detail: String,
    plate: Option<String>,
}

impl Recorded {
    pub fn of(page: &Page) -> Self {
        Self {
            size: page.size(),
            marks: page.marks(),
            image: None,
            title: String::new(),
            detail: String::new(),
            plate: None,
        }
    }

    pub fn picture(
        path: &Path,
        title: &str,
        detail: &str,
        plate: Option<&str>,
    ) -> Result<Self, Fault> {
        let raster = grana_graphics::read(path).map_err(|error| Fault::Read {
            path: path.display().to_string(),
            detail: error.to_string(),
        })?;
        Ok(Self {
            size: raster.size(),
            marks: Vec::new(),
            image: Some(path.to_path_buf()),
            title: title.to_string(),
            detail: detail.to_string(),
            plate: plate.map(str::to_string),
        })
    }

    pub fn size(&self) -> [u32; 2] {
        self.size
    }

    pub fn marks(&self) -> &[Mark] {
        &self.marks
    }

    pub fn image(&self) -> Option<&Path> {
        self.image.as_deref()
    }

    pub fn title(&self) -> &str {
        &self.title
    }

    pub fn detail(&self) -> &str {
        &self.detail
    }

    pub fn plate(&self) -> Option<&str> {
        self.plate.as_deref()
    }

    pub fn raster(&self) -> Result<grana_graphics::Raster, Fault> {
        let image = self.image.as_deref().ok_or(Fault::RecordedNoPicture)?;
        let raster = grana_graphics::read(image).map_err(|error| Fault::Read {
            path: image.display().to_string(),
            detail: error.to_string(),
        })?;
        if raster.size() != self.size {
            return Err(Fault::RecordedSize {
                path: image.display().to_string(),
                width: raster.width(),
                height: raster.height(),
                page_width: self.size[0],
                page_height: self.size[1],
            });
        }
        Ok(raster)
    }

    pub fn encode(pages: &[Self]) -> Result<String, Fault> {
        let records = pages
            .iter()
            .map(|page| {
                Ok(PageRecord {
                    size: page.size,
                    marks: page
                        .marks
                        .iter()
                        .map(MarkRecord::of)
                        .collect::<Result<Vec<_>, Fault>>()?,
                    image: page
                        .image
                        .as_ref()
                        .and_then(|path| path.file_name())
                        .map(|name| name.to_string_lossy().into_owned()),
                    title: page.title.clone(),
                    detail: page.detail.clone(),
                    plate: page.plate.clone(),
                })
            })
            .collect::<Result<Vec<_>, Fault>>()?;
        toml::to_string(&PageRecords { pages: records }).map_err(|error| Fault::PageSerialize {
            detail: error.to_string(),
        })
    }

    pub fn decode(text: &str) -> Result<Vec<Self>, Fault> {
        let records = toml::from_str::<PageRecords>(text)
            .map_err(|error| Fault::PageParse {
                detail: error.to_string(),
            })?
            .pages;
        records.into_iter().map(PageRecord::into_page).collect()
    }

    pub fn write(path: &Path, pages: &[Self]) -> Result<(), Fault> {
        grana_file::write(path, Self::encode(pages)?.as_bytes()).map_err(|error| Fault::Write {
            path: path.display().to_string(),
            detail: error.to_string(),
        })
    }

    pub fn read(path: &Path) -> Result<Vec<Self>, Fault> {
        let bytes = std::fs::read(path).map_err(|error| Fault::Read {
            path: path.display().to_string(),
            detail: error.to_string(),
        })?;
        let text = std::str::from_utf8(&bytes).map_err(|error| Fault::PageUtf8 {
            path: path.display().to_string(),
            detail: error.to_string(),
        })?;
        let mut pages = Self::decode(text)?;
        if let Some(parent) = path.parent() {
            for page in &mut pages {
                if let Some(image) = &page.image
                    && image.is_relative()
                {
                    page.image = Some(parent.join(image));
                }
            }
        }
        Ok(pages)
    }
}

#[derive(serde::Serialize, serde::Deserialize)]
struct PageRecords {
    #[serde(default)]
    pages: Vec<PageRecord>,
}

#[derive(serde::Serialize, serde::Deserialize)]
struct PageRecord {
    size: [u32; 2],
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    marks: Vec<MarkRecord>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    image: Option<String>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    title: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    detail: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    plate: Option<String>,
}

impl PageRecord {
    fn into_page(self) -> Result<Recorded, Fault> {
        Ok(Recorded {
            size: self.size,
            marks: self
                .marks
                .into_iter()
                .map(MarkRecord::into_mark)
                .collect::<Result<Vec<_>, Fault>>()?,
            image: self.image.map(PathBuf::from),
            title: self.title,
            detail: self.detail,
            plate: self.plate,
        })
    }
}

#[derive(serde::Serialize, serde::Deserialize)]
enum MarkRecord {
    Rect {
        rect: [f32; 4],
        corners: [f32; 4],
        color: [f32; 4],
        clip: [f32; 4],
    },
    Gradient {
        rect: [f32; 4],
        corners: [f32; 4],
        top: [f32; 4],
        bottom: [f32; 4],
        clip: [f32; 4],
    },
    Border {
        rect: [f32; 4],
        corners: [f32; 4],
        width: f32,
        color: [f32; 4],
        clip: [f32; 4],
    },
    Triangle {
        corners: [[f32; 2]; 3],
        color: [f32; 4],
        clip: [f32; 4],
    },
    Segment {
        from: [f32; 2],
        to: [f32; 2],
        width: f32,
        start: [f32; 4],
        end: [f32; 4],
        clip: [f32; 4],
    },
    Arc {
        center: [f32; 2],
        radius: f32,
        width: f32,
        start: f32,
        sweep: f32,
        color: [f32; 4],
        clip: [f32; 4],
    },
    Outline {
        contours: Vec<ContourRecord>,
        color: [f32; 4],
        clip: [f32; 4],
    },
}

impl MarkRecord {
    fn of(mark: &Mark) -> Result<Self, Fault> {
        Ok(match *mark {
            Mark::Rect {
                rect,
                corners,
                color,
                clip,
            } => Self::Rect {
                rect: rect_of(rect),
                corners: corners_of(corners, rect),
                color: color_of(color),
                clip: rect_of(clip),
            },
            Mark::Gradient {
                rect,
                corners,
                top,
                bottom,
                clip,
            } => Self::Gradient {
                rect: rect_of(rect),
                corners: corners_of(corners, rect),
                top: color_of(top),
                bottom: color_of(bottom),
                clip: rect_of(clip),
            },
            Mark::Border {
                rect,
                corners,
                width,
                color,
                clip,
            } => Self::Border {
                rect: rect_of(rect),
                corners: corners_of(corners, rect),
                width,
                color: color_of(color),
                clip: rect_of(clip),
            },
            Mark::Triangle {
                corners,
                color,
                clip,
            } => Self::Triangle {
                corners,
                color: color_of(color),
                clip: rect_of(clip),
            },
            Mark::Segment {
                from,
                to,
                width,
                start,
                end,
                clip,
            } => Self::Segment {
                from,
                to,
                width,
                start: color_of(start),
                end: color_of(end),
                clip: rect_of(clip),
            },
            Mark::Arc {
                center,
                radius,
                width,
                start,
                sweep,
                color,
                clip,
            } => Self::Arc {
                center,
                radius,
                width,
                start,
                sweep,
                color: color_of(color),
                clip: rect_of(clip),
            },
            Mark::Outline {
                ref contours,
                color,
                clip,
            } => Self::Outline {
                contours: contours.iter().map(ContourRecord::of).collect(),
                color: color_of(color),
                clip: rect_of(clip),
            },
            Mark::Bitmap { .. } => {
                return Err(Fault::RecordedBitmap);
            }
        })
    }

    fn into_mark(self) -> Result<Mark, Fault> {
        Ok(match self {
            Self::Rect {
                rect,
                corners,
                color,
                clip,
            } => Mark::Rect {
                rect: into_rect(rect),
                corners: into_corners(corners),
                color: into_color(color),
                clip: into_rect(clip),
            },
            Self::Gradient {
                rect,
                corners,
                top,
                bottom,
                clip,
            } => Mark::Gradient {
                rect: into_rect(rect),
                corners: into_corners(corners),
                top: into_color(top),
                bottom: into_color(bottom),
                clip: into_rect(clip),
            },
            Self::Border {
                rect,
                corners,
                width,
                color,
                clip,
            } => Mark::Border {
                rect: into_rect(rect),
                corners: into_corners(corners),
                width,
                color: into_color(color),
                clip: into_rect(clip),
            },
            Self::Triangle {
                corners,
                color,
                clip,
            } => Mark::Triangle {
                corners,
                color: into_color(color),
                clip: into_rect(clip),
            },
            Self::Segment {
                from,
                to,
                width,
                start,
                end,
                clip,
            } => Mark::Segment {
                from,
                to,
                width,
                start: into_color(start),
                end: into_color(end),
                clip: into_rect(clip),
            },
            Self::Arc {
                center,
                radius,
                width,
                start,
                sweep,
                color,
                clip,
            } => Mark::Arc {
                center,
                radius,
                width,
                start,
                sweep,
                color: into_color(color),
                clip: into_rect(clip),
            },
            Self::Outline {
                contours,
                color,
                clip,
            } => Mark::Outline {
                contours: contours
                    .into_iter()
                    .map(ContourRecord::into_contour)
                    .collect(),
                color: into_color(color),
                clip: into_rect(clip),
            },
        })
    }
}

#[derive(serde::Serialize, serde::Deserialize)]
struct ContourRecord {
    start: [f32; 2],
    curves: Vec<CurveRecord>,
}

impl ContourRecord {
    fn of(contour: &Contour) -> Self {
        Self {
            start: contour.start(),
            curves: contour.curves().iter().map(CurveRecord::of).collect(),
        }
    }

    fn into_contour(self) -> Contour {
        let mut contour = Contour::new(self.start);
        for curve in self.curves {
            contour.push(curve.into_curve());
        }
        contour
    }
}

#[derive(serde::Serialize, serde::Deserialize)]
enum CurveRecord {
    Line([f32; 2]),
    Quad([f32; 2], [f32; 2]),
    Cubic([f32; 2], [f32; 2], [f32; 2]),
}

impl CurveRecord {
    fn of(curve: &Curve) -> Self {
        match *curve {
            Curve::Line(point) => Self::Line(point),
            Curve::Quad(control, point) => Self::Quad(control, point),
            Curve::Cubic(first, second, point) => Self::Cubic(first, second, point),
        }
    }

    fn into_curve(self) -> Curve {
        match self {
            Self::Line(point) => Curve::Line(point),
            Self::Quad(control, point) => Curve::Quad(control, point),
            Self::Cubic(first, second, point) => Curve::Cubic(first, second, point),
        }
    }
}

fn rect_of(rect: Rect) -> [f32; 4] {
    [
        rect.min.x,
        rect.min.y,
        rect.max.x - rect.min.x,
        rect.max.y - rect.min.y,
    ]
}

fn into_rect(rect: [f32; 4]) -> Rect {
    Rect::from_min_size(Vec2::new(rect[0], rect[1]), Vec2::new(rect[2], rect[3]))
}

fn corners_of(corners: Corners, rect: Rect) -> [f32; 4] {
    let resolved = corners.resolved(rect.size());
    [
        resolved.top_left,
        resolved.top_right,
        resolved.bottom_right,
        resolved.bottom_left,
    ]
}

fn into_corners(corners: [f32; 4]) -> Corners {
    Corners {
        top_left: corners[0],
        top_right: corners[1],
        bottom_right: corners[2],
        bottom_left: corners[3],
    }
}

fn color_of(color: Color) -> [f32; 4] {
    [color.red, color.green, color.blue, color.alpha]
}

fn into_color(color: [f32; 4]) -> Color {
    Color::rgba(color[0], color[1], color[2], color[3])
}
