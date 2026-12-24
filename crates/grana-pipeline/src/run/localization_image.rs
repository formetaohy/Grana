use grana_base::sync::Cancel;
use std::path::{Path, PathBuf};

use grana_analysis::localization::{
    CompositionEntry, CompositionSpec, LocalizationComposition, LocalizationDepth,
    LocalizationGeometry, LocalizationLayout, LocalizationPreview, LocalizationRenderer,
};
use grana_core::{Calibration, Extent, Level, Spacing, VoxelData};
use grana_format::archive::{Block, Channel, Fill, ImageSpec};
use grana_graphics::{Bitmap, Overlay};
use grana_object::LocalizationSpec;

use super::localization_window::LocalizationWindow;
use crate::event::Event;
use grana_base::fault::Fault;

const COMPOSITION_CHANNELS: [(&str, [f32; 3]); 3] = [
    ("Red", [1.0, 0.0, 0.0]),
    ("Green", [0.0, 1.0, 0.0]),
    ("Blue", [0.0, 0.0, 1.0]),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Raster {
    Png,
    Stack,
}

impl Raster {
    fn of(path: &Path) -> Result<Self, Fault> {
        let extension = path
            .extension()
            .and_then(|value| value.to_str())
            .map(str::to_ascii_lowercase);
        match extension.as_deref() {
            Some("png") => Ok(Self::Png),
            Some("tif" | "tiff") => Ok(Self::Stack),
            Some(other) => Err(Fault::SuperResolutionFormat {
                extension: other.to_string(),
            }),
            None => Err(Fault::SuperResolutionExtension),
        }
    }
}

pub struct LocalizationImageRequest {
    window: LocalizationWindow,
    spec: LocalizationSpec,
    pixel: f32,
    calibration: Calibration,
    name: String,
    layer: usize,
    raster: Raster,
    path: PathBuf,
}

impl LocalizationImageRequest {
    pub fn new(
        window: LocalizationWindow,
        spec: LocalizationSpec,
        pixel: f32,
        calibration: Calibration,
        name: &str,
        layer: usize,
        path: &Path,
    ) -> Result<Self, Fault> {
        assert!(
            pixel.is_finite() && pixel > 0.0,
            "a super-resolution image knows its positive camera pixel"
        );
        assert!(
            !name.trim().is_empty(),
            "a super-resolution image carries a name"
        );
        Ok(Self {
            window,
            spec,
            pixel,
            calibration,
            name: name.to_string(),
            layer,
            raster: Raster::of(path)?,
            path: path.to_path_buf(),
        })
    }
}

pub fn localization_image(
    request: LocalizationImageRequest,
    cancel: &Cancel,
    sink: &mut dyn FnMut(Event),
) -> Result<Option<LocalizationPreview>, Fault> {
    let LocalizationImageRequest {
        window,
        spec,
        pixel,
        calibration,
        name,
        layer,
        raster,
        path,
    } = request;
    sink(Event::Progress {
        time: 0,
        done: 0,
        total: 0,
    });
    let report = std::cell::RefCell::new(&mut *sink);
    let tick = |done: usize, total: usize| {
        (report.borrow_mut())(Event::Progress {
            time: 0,
            done,
            total,
        });
        !cancel.cancelled()
    };
    let Some(layout) = LocalizationLayout::new(&window, spec, pixel, &tick)? else {
        sink(Event::Done);
        return Ok(None);
    };
    let geometry = layout.geometry();
    let depth = layout.depth();
    let mut renderer = LocalizationRenderer::new(
        &window,
        spec.filter(),
        geometry,
        depth,
        layout.groups().clone(),
        layout.weight(),
        &tick,
    )?;
    renderer.survey()?;
    if cancel.cancelled() {
        sink(Event::Done);
        return Ok(None);
    }
    let pixel = geometry.pixel();
    let slice = if depth.step() > 0.0 {
        depth.step()
    } else {
        pixel
    };
    let preview = match raster {
        Raster::Png => {
            renderer.begin(layer as u32)?;
            grana_graphics::write_stream(&path, geometry.size(), &mut |_, row| renderer.row(row))
                .map_err(|error| Fault::Write {
                path: path.display().to_string(),
                detail: error.to_string(),
            })?;
            None
        }
        Raster::Stack => Some(write_quantitative(
            &path,
            &name,
            &mut renderer,
            StackSpace {
                geometry,
                depth,
                spacing: [pixel, pixel, slice],
                calibration,
            },
            cancel,
        )?),
    };
    sink(Event::Done);
    Ok(preview)
}

pub fn localization_overlay(
    preview: &LocalizationPreview,
    tint: [f32; 3],
    opacity: f32,
) -> Overlay {
    let bitmap = Bitmap::new(preview.size(), preview.shared());
    let depth = preview.depth();
    let layer = preview.layer();
    let [width, height] = preview.extent();
    let origin = preview.origin();
    let z = 0.5 * (depth.lower(layer) + depth.upper(layer));
    let corners = [
        [origin[0], origin[1], z],
        [origin[0] + width, origin[1], z],
        [origin[0] + width, origin[1] + height, z],
        [origin[0], origin[1] + height, z],
    ];
    Overlay::new(bitmap, corners, grana_core::srgb_to_linear(tint), opacity)
}

fn write_quantitative(
    path: &Path,
    name: &str,
    renderer: &mut LocalizationRenderer<'_>,
    space: StackSpace,
    cancel: &Cancel,
) -> Result<LocalizationPreview, Fault> {
    let StackSpace {
        geometry,
        depth,
        spacing,
        calibration,
    } = space;
    let size = geometry.size();
    let layers = depth.layers();
    let mut planes = Vec::with_capacity(layers as usize);
    for layer in 0..layers {
        if cancel.cancelled() {
            return Err(Fault::Cancelled);
        }
        planes.push(renderer.layer_intensity(layer).map_err(Fault::from)?);
    }
    let layer = layers / 2;
    renderer.begin(layer).map_err(Fault::from)?;
    let mut rgb = vec![0u8; size[0] as usize * size[1] as usize * 3];
    for row in rgb.chunks_mut(size[0] as usize * 3) {
        renderer.row_rgb(row).map_err(Fault::from)?;
    }
    let preview = LocalizationPreview::of_layer(geometry, depth, layer, &rgb);
    let level = Level::new(
        Extent::new(size[0], size[1], layers),
        Spacing::new(spacing[0], spacing[1], spacing[2]),
    );
    let levels = [level];
    let (mut low, mut high) = (f32::INFINITY, f32::NEG_INFINITY);
    for plane_values in &planes {
        for &value in plane_values {
            if value < low {
                low = value;
            }
            if value > high {
                high = value;
            }
        }
    }
    let (low, high) = if low.is_finite() && high.is_finite() {
        (low, high.max(low + 1.0e-6))
    } else {
        (0.0, 1.0)
    };
    let channel = Channel {
        name,
        tint: [1.0, 1.0, 1.0],
        data: grana_core::Intensity::new(low, high),
        window: grana_core::Intensity::new(low, high),
        background: 0.0,
        color_table: None,
        illumination: None,
        appearance: None,
        no_data: grana_core::NoData::zero(grana_core::VoxelFormat::F32),
        semantics: grana_core::VoxelSemantics::Scalar,
    };
    let channels = std::slice::from_ref(&channel);
    let origin_xy = geometry.origin();
    let z_center = 0.5 * (depth.lower(0) + depth.upper(0));
    let target_corner = [
        f64::from(origin_xy[0]),
        f64::from(origin_xy[1]),
        f64::from(z_center) - 0.5 * f64::from(spacing[2]),
    ];
    let level_origin = level.origin();
    let placement = [
        (target_corner[0] - f64::from(level_origin[0])) as f32,
        (target_corner[1] - f64::from(level_origin[1])) as f32,
        (target_corner[2] - f64::from(level_origin[2])) as f32,
    ];
    let fill = |block: Block| -> Result<VoxelData, String> {
        if block.channel != 0 || block.origin[2] >= layers {
            return Err(
                "a quantitative localization plane names its single channel and layer".to_string(),
            );
        }
        let plane_values = &planes[block.origin[2] as usize];
        let width = size[0] as usize;
        let height = size[1] as usize;
        let mut values = vec![0.0f32; block.voxels()];
        for line in 0..block.extent[1] as usize {
            let y = block.origin[1] as usize + line;
            if y >= height {
                continue;
            }
            let row_start = y * width + block.origin[0] as usize;
            let dst = line * block.extent[0] as usize;
            let take = (block.extent[0] as usize).min(width - block.origin[0] as usize);
            values[dst..dst + take].copy_from_slice(&plane_values[row_start..row_start + take]);
        }
        Ok(VoxelData::F32(values))
    };
    let mut progress = |_: usize, _: usize| {};
    grana_format::tiff::write_archive(
        path,
        &mut ImageSpec {
            name,
            channels,
            levels: &levels,
            placement,
            frames: 1,
            interval: None,
            sample: grana_core::VoxelFormat::F32,
            calibration,
            orientations: [None; 3],
            fill: Fill::EveryLevel(&fill),
            cancel,
            progress: &mut progress,
            sidecar: None,
            metadata: &[],
        },
    )
    .map_err(|error| Fault::Write {
        path: path.display().to_string(),
        detail: error.to_string(),
    })?;
    Ok(preview)
}

struct StackSpace {
    geometry: LocalizationGeometry,
    depth: LocalizationDepth,
    spacing: [f32; 3],
    calibration: Calibration,
}

fn write_stack(
    path: &Path,
    name: &str,
    layered: &mut impl Layered,
    space: StackSpace,
    cancel: &Cancel,
) -> Result<LocalizationPreview, Fault> {
    let StackSpace {
        geometry,
        depth,
        spacing,
        calibration,
    } = space;
    let size = geometry.size();
    let layers = depth.layers();
    let rendered = render_stack(layered, size, layers, cancel)?;
    let plane = size[0] as usize * 3 * size[1] as usize;
    let pixels = &rendered.bytes().ok_or(Fault::RenderedMapped)?[..plane * layers as usize];
    let layer = layers / 2;
    let preview = LocalizationPreview::of_layer(
        geometry,
        depth,
        layer,
        &pixels[plane * layer as usize..plane * (layer as usize + 1)],
    );
    let levels = [Level::new(
        Extent::new(size[0], size[1], layers),
        Spacing::new(spacing[0], spacing[1], spacing[2]),
    )];
    let channels = COMPOSITION_CHANNELS.map(|(name, tint)| Channel {
        name,
        tint,
        data: grana_core::Intensity::new(0.0, 1.0),
        window: grana_core::Intensity::new(0.0, 1.0),
        background: 0.0,
        color_table: None,
        illumination: None,
        appearance: None,
        no_data: grana_core::NoData::zero(grana_core::VoxelFormat::U8),
        semantics: grana_core::VoxelSemantics::Scalar,
    });
    let fill = |block: Block| -> Result<VoxelData, String> {
        let width = size[0] as usize;
        let origin = block.origin;
        let extent = block.extent;
        let mut values = vec![0u8; block.voxels()];
        for line in 0..extent[1] as usize {
            let row =
                &pixels[((origin[2] as usize * size[1] as usize) + line + origin[1] as usize)
                    * width
                    * 3..];
            let start = line * extent[0] as usize;
            let held = &mut values[start..start + extent[0] as usize];
            for (column, value) in held.iter_mut().enumerate() {
                *value = row[(origin[0] as usize + column) * 3 + block.channel];
            }
        }
        Ok(VoxelData::U8(values))
    };
    let mut progress = |_: usize, _: usize| {};
    grana_format::tiff::write_archive(
        path,
        &mut ImageSpec {
            name,
            channels: &channels,
            levels: &levels,
            placement: [0.0; 3],
            frames: 1,
            interval: None,
            sample: grana_core::VoxelFormat::U8,
            calibration,
            orientations: [None; 3],
            fill: Fill::EveryLevel(&fill),
            cancel,
            progress: &mut progress,
            sidecar: None,
            metadata: &[],
        },
    )
    .map_err(|error| Fault::Write {
        path: path.display().to_string(),
        detail: error.to_string(),
    })?;
    Ok(preview)
}

pub struct CompositionSource {
    window: LocalizationWindow,
    spec: LocalizationSpec,
    tint: [f32; 3],
}

impl CompositionSource {
    pub fn new(window: LocalizationWindow, spec: LocalizationSpec, tint: [f32; 3]) -> Self {
        assert!(
            tint.iter().all(|value| (0.0..=1.0).contains(value)),
            "a composed source tints within the unit interval"
        );
        Self { window, spec, tint }
    }
}

pub struct LocalizationCompositionRequest {
    sources: Vec<CompositionSource>,
    name: String,
    calibration: Calibration,
    path: PathBuf,
}

impl LocalizationCompositionRequest {
    pub fn new(
        sources: Vec<CompositionSource>,
        name: &str,
        calibration: Calibration,
        path: &Path,
    ) -> Result<Self, Fault> {
        if sources.is_empty() {
            return Err(Fault::ComposeEmpty);
        }
        assert!(!name.trim().is_empty(), "a composed image carries a name");
        if Raster::of(path)? != Raster::Stack {
            return Err(Fault::ComposeTiff);
        }
        Ok(Self {
            sources,
            name: name.to_string(),
            calibration,
            path: path.to_path_buf(),
        })
    }
}

pub fn localization_composition(
    request: LocalizationCompositionRequest,
    cancel: &Cancel,
    sink: &mut dyn FnMut(Event),
) -> Result<(), Fault> {
    let LocalizationCompositionRequest {
        sources,
        name,
        calibration,
        path,
    } = request;
    sink(Event::Progress {
        time: 0,
        done: 0,
        total: 0,
    });
    let spec =
        CompositionSpec::covering(&sources.iter().map(|source| source.spec).collect::<Vec<_>>())
            .ok_or(Fault::ComposeEmpty)?;
    let report = std::cell::RefCell::new(&mut *sink);
    let tick = |done: usize, total: usize| {
        (report.borrow_mut())(Event::Progress {
            time: 0,
            done,
            total,
        });
        !cancel.cancelled()
    };
    let entries = sources
        .iter()
        .map(|source| CompositionEntry::new(&source.window, source.spec.filter(), source.tint))
        .collect::<Vec<_>>();
    let mut composition = LocalizationComposition::new(&entries, spec, &tick)?;
    if cancel.cancelled() {
        sink(Event::Done);
        return Ok(());
    }
    let geometry = composition.geometry();
    let depth = composition.depth();
    let pixel = geometry.pixel();
    let slice = if depth.step() > 0.0 {
        depth.step()
    } else {
        pixel
    };
    write_stack(
        &path,
        &name,
        &mut composition,
        StackSpace {
            geometry,
            depth,
            spacing: [pixel, pixel, slice],
            calibration,
        },
        cancel,
    )?;
    sink(Event::Done);
    Ok(())
}

trait Layered {
    fn begin_layer(&mut self, layer: u32) -> Result<(), Fault>;

    fn compose_row(&mut self, row: &mut [u8]) -> Result<(), Fault>;
}

impl Layered for LocalizationRenderer<'_> {
    fn begin_layer(&mut self, layer: u32) -> Result<(), Fault> {
        self.begin(layer).map_err(Fault::from)
    }

    fn compose_row(&mut self, row: &mut [u8]) -> Result<(), Fault> {
        self.row_rgb(row).map_err(Fault::from)
    }
}

impl Layered for LocalizationComposition<'_> {
    fn begin_layer(&mut self, layer: u32) -> Result<(), Fault> {
        self.begin(layer).map_err(Fault::from)
    }

    fn compose_row(&mut self, row: &mut [u8]) -> Result<(), Fault> {
        self.row_rgb(row).map_err(Fault::from)
    }
}

fn render_stack(
    layered: &mut impl Layered,
    size: [u32; 2],
    layers: u32,
    cancel: &Cancel,
) -> Result<grana_store::Scratch, Fault> {
    let stride = size[0] as usize * 3;
    let plane = stride * size[1] as usize;
    let mut pixels = grana_store::Scratch::acquire((plane * layers as usize) as u64)
        .map_err(|error| Fault::external(error.to_string()))?;
    let held = pixels
        .bytes_mut()
        .map_err(|error| Fault::external(error.to_string()))?;
    for layer in 0..layers {
        if cancel.cancelled() {
            return Err(Fault::Cancelled);
        }
        let start = layer as usize * plane;
        let rows = &mut held[start..start + plane];
        layered.begin_layer(layer)?;
        for row in rows.chunks_mut(stride) {
            layered.compose_row(row)?;
        }
    }
    Ok(pixels)
}
