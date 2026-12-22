pub mod annotate;
mod figure;
mod legend;
mod plate;
mod render;

use std::path::{Path, PathBuf};

pub use figure::{
    Axis, Figure, Legend, LegendItem, LegendKind, MAX_COLUMNS, MAX_PANELS, Panel, PanelKind, Scale,
};
pub use legend::{legends, merge as merge_legends};
pub use plate::{
    PlateCell, PlateCellPlan, PlateField, PlateGrid, PlateLayout, PlateSheet, page as plate_page,
    plan_plate,
};
pub use render::{Content, Layout, Slot, WIDTH, layout, page, panel_letter, panel_size};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    Png,
    Svg,
    Pdf,
}

impl Format {
    pub const ALL: [Self; 3] = [Self::Png, Self::Svg, Self::Pdf];

    pub fn extension(self) -> &'static str {
        match self {
            Self::Png => "png",
            Self::Svg => "svg",
            Self::Pdf => "pdf",
        }
    }

    pub fn of_path(path: &Path) -> Option<Self> {
        match path
            .extension()
            .and_then(|extension| extension.to_str())
            .map(str::to_ascii_lowercase)
            .as_deref()
        {
            Some("png") => Some(Self::Png),
            Some("svg") => Some(Self::Svg),
            Some("pdf") => Some(Self::Pdf),
            _ => None,
        }
    }
}

pub fn write(
    path: &Path,
    format: Format,
    pages: &[grana_graphics::vector::Page],
) -> Result<PathBuf, grana_base::fault::Fault> {
    write_with_metadata(path, format, pages, &[])
}

pub fn write_with_metadata(
    path: &Path,
    format: Format,
    pages: &[grana_graphics::vector::Page],
    metadata: &[(String, String)],
) -> Result<PathBuf, grana_base::fault::Fault> {
    assert!(
        !pages.is_empty(),
        "a figure document holds at least one page"
    );
    match format {
        Format::Png => {
            let raster = grana_page::rasterize(&pages[0])?;
            let text = metadata
                .first()
                .map(|(key, value)| (key.as_str(), value.as_str()));
            grana_graphics::write_with_text(path, &raster, text).map_err(|error| {
                grana_base::fault::Fault::Write {
                    path: path.display().to_string(),
                    detail: error.to_string(),
                }
            })?;
            Ok(path.to_path_buf())
        }
        Format::Svg => {
            if pages.len() != 1 {
                return Err(grana_base::fault::Fault::SvgPages {
                    path: path.display().to_string(),
                    pages: pages.len(),
                });
            }
            let mut document = grana_graphics::vector::Document::of(pages[0].clone());
            for (key, value) in metadata {
                document.set_metadata(key.clone(), value.clone());
            }
            let bytes = grana_graphics::vector::write_svg_document(&document);
            grana_file::write(path, bytes.as_bytes()).map_err(|error| {
                grana_base::fault::Fault::Write {
                    path: path.display().to_string(),
                    detail: error.to_string(),
                }
            })?;
            Ok(path.to_path_buf())
        }
        Format::Pdf => {
            let mut document = grana_graphics::vector::Document::new();
            for page in pages {
                document.push(page.clone());
            }
            for (key, value) in metadata {
                document.set_metadata(key.clone(), value.clone());
            }
            grana_page::write_document(path, grana_page::Format::Pdf, &document)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use grana_core::Space;

    #[test]
    fn figure_plate_writes_png_svg_and_pdf() {
        let figure = Figure {
            title: "Plate".to_string(),
            columns: 2,
            panels: vec![
                Panel {
                    title: "View".to_string(),
                    kind: PanelKind::View {
                        view: "View 1".to_string(),
                    },
                },
                Panel {
                    title: "Note".to_string(),
                    kind: PanelKind::Note {
                        text: "Measured at 10 um".to_string(),
                    },
                },
            ],
            scale: Scale::default(),
            legend: Legend::default(),
        };
        assert!(figure.valid());
        let image = grana_graphics::Raster::solid(80, 50, [64, 128, 192, 255]);
        let contents = [
            Content::View {
                image: &image,
                world_per_point: 0.25,
                space: Space::Physical,
            },
            Content::Note,
        ];
        let legends = [LegendItem {
            title: "Objects".to_string(),
            kind: LegendKind::Swatches {
                colors: vec![[1.0, 0.0, 0.0]],
            },
        }];
        let page = page(&figure, &contents, &legends).unwrap();
        let root = std::env::temp_dir().join(format!("grana-figure-test-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let metadata = [(
            grana_core::ORIENTATION_KEY.to_string(),
            "convention=neurological; view=slice; axes=0:R/L,1:A/P,2:I/S; left=R; right=L; up=S; down=I"
                .to_string(),
        )];
        for format in Format::ALL {
            let path = root.join(format!("plate.{}", format.extension()));
            write_with_metadata(&path, format, std::slice::from_ref(&page), &metadata).unwrap();
            let bytes = std::fs::read(&path).unwrap();
            assert!(bytes.len() > 32);
            match format {
                Format::Png => {
                    assert_eq!(&bytes[..4], &[0x89, b'P', b'N', b'G']);
                    assert_eq!(
                        grana_graphics::text(&path, grana_core::ORIENTATION_KEY)
                            .unwrap()
                            .as_deref(),
                        Some(metadata[0].1.as_str())
                    );
                }
                Format::Svg => {
                    assert!(bytes.starts_with(b"<?xml"));
                    assert!(String::from_utf8_lossy(&bytes).contains(&metadata[0].1));
                }
                Format::Pdf => {
                    assert!(bytes.starts_with(b"%PDF"));
                    assert!(String::from_utf8_lossy(&bytes).contains(&metadata[0].1));
                }
            }
        }
        std::fs::remove_dir_all(&root).unwrap();
    }
}
