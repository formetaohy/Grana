use std::ops::Range;
use std::path::{Path, PathBuf};

use grana_volume::{Census, ChannelInfo, Extent, Level, Pyramid, VoxelData};

use crate::lif::Error;
use crate::lif::container::{Container, Kind};
use crate::lif::geometry::{self, Geometry, ViewSpec, bytes_needed};
use crate::lif::mosaic::{self, Layout};
use crate::lif::store::Store;
use crate::lif::xml::{Axis, ImageNode, parse};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Scene {
    extent: Extent,
    channels: usize,
    frames: u32,
    name: Option<String>,
}

impl Scene {
    fn new(extent: Extent, channels: usize, frames: u32, name: Option<String>) -> Self {
        Self {
            extent,
            channels,
            frames,
            name,
        }
    }

    pub fn extent(&self) -> Extent {
        self.extent
    }

    pub fn channels(&self) -> usize {
        self.channels
    }

    pub fn frames(&self) -> u32 {
        self.frames
    }

    pub fn name(&self) -> Option<&str> {
        self.name.as_deref()
    }
}

#[derive(Clone, Copy, Debug)]
struct BlockRef {
    store: usize,
    data_offset: u64,
    data_len: u64,
}

#[derive(Clone, Copy, Debug)]
struct Exposed {
    entry: usize,
    split: u32,
}

struct TileRows<'a> {
    block: BlockRef,
    node: &'a ImageNode,
    geometry: &'a Geometry,
    time: u32,
    channel: u32,
    z: Range<u32>,
    split: u32,
    tile: u32,
    local: &'a [Range<u32>; 2],
    out: &'a mut [u8],
    row_bytes: usize,
    origin: usize,
    slice_bytes: usize,
}

struct Document {
    path: PathBuf,
    stores: Vec<Store>,
    nodes: Vec<ImageNode>,
    geometries: Vec<Option<Geometry>>,
    blocks: Vec<Option<BlockRef>>,
    layouts: Vec<Option<Layout>>,
    exposed: Vec<Exposed>,
    scenes: Vec<Scene>,
}

pub struct Image {
    path: PathBuf,
    name: String,
    entry: usize,
    split: u32,
    scenes: Vec<Scene>,
    pyramid: Pyramid,
    views: Vec<ViewSpec>,
    document: Document,
}

pub fn scenes(path: &Path) -> Result<Vec<Scene>, Error> {
    Ok(Document::open(path)?.scenes)
}

pub fn scene_count(path: &Path) -> Result<usize, Error> {
    Ok(Document::open(path)?.scenes.len())
}

pub fn dataset_name(path: &Path) -> String {
    path.file_stem()
        .and_then(|stem| stem.to_str())
        .filter(|stem| !stem.is_empty())
        .unwrap_or("LIF")
        .to_string()
}

impl Document {
    fn open(path: &Path) -> Result<Self, Error> {
        let store = Store::open(path)?;
        let container = Container::open(&store)?;
        let nodes = parse(&container.xml, path)?;
        let mut stores = vec![store];
        let mut sidecar: Option<Container> = None;
        if container.kind == Kind::Lif
            && let Some(sidecar_path) = sidecar_of(path)
        {
            let sidecar_store = Store::open(&sidecar_path)?;
            let opened = Container::open(&sidecar_store)?;
            stores.push(sidecar_store);
            sidecar = Some(opened);
        }
        let mut blocks = Vec::with_capacity(nodes.len());
        for node in &nodes {
            let located = if node.flim.is_some() && node.memory_block_id.is_empty() {
                None
            } else {
                container
                    .block(&node.memory_block_id)
                    .map(|block| BlockRef {
                        store: 0,
                        data_offset: block.data_offset,
                        data_len: block.data_len,
                    })
                    .or_else(|| {
                        sidecar.as_ref().and_then(|side| {
                            side.block(&node.memory_block_id).map(|block| BlockRef {
                                store: 1,
                                data_offset: block.data_offset,
                                data_len: block.data_len,
                            })
                        })
                    })
            };
            blocks.push(located);
        }
        let mut geometries = Vec::with_capacity(nodes.len());
        let mut layouts = Vec::with_capacity(nodes.len());
        for node in &nodes {
            if node.flim.is_some() {
                geometries.push(None);
                layouts.push(None);
                continue;
            }
            let made = Geometry::of(node, path)?;
            let layout = if made.mosaic > 1 {
                Some(mosaic::layout(
                    path,
                    &node.path,
                    made.mosaic,
                    made.sx,
                    made.sy,
                    match (
                        geometry::metre_step(node.dim(Axis::X)),
                        geometry::metre_step(node.dim(Axis::Y)),
                    ) {
                        (Some(x), Some(y)) => Some((x, y)),
                        _ => None,
                    },
                    node.tile_scan.as_ref(),
                )?)
            } else {
                None
            };
            geometries.push(Some(made));
            layouts.push(layout);
        }
        let mut exposed = Vec::new();
        let mut scenes = Vec::new();
        for (entry, node) in nodes.iter().enumerate() {
            if let Some(flim) = &node.flim {
                let extent = Extent::checked(flim.size("X"), flim.size("Y"), flim.size("Z"))
                    .ok_or_else(|| {
                        Error::metadata(path, "the image extent is outside the supported range")
                    })?;
                exposed.push(Exposed { entry, split: 0 });
                scenes.push(Scene::new(
                    extent,
                    flim.size("C") as usize,
                    flim.size("T"),
                    scene_name(&node.path, None),
                ));
                continue;
            }
            let made = geometries[entry]
                .as_ref()
                .expect("a readable image holds its geometry");
            for split in 0..made.split_count.max(1) {
                exposed.push(Exposed { entry, split });
                scenes.push(Scene::new(
                    extent_of(made, layouts[entry].as_ref()).ok_or_else(|| {
                        Error::metadata(path, "the image extent is outside the supported range")
                    })?,
                    made.size_c as usize,
                    made.size_t,
                    scene_name(&node.path, made.split_label(split)),
                ));
            }
        }
        Ok(Self {
            path: path.to_path_buf(),
            stores,
            nodes,
            geometries,
            blocks,
            layouts,
            exposed,
            scenes,
        })
    }

    fn region_data(
        &self,
        exposed: Exposed,
        time: u32,
        channel: u32,
        ranges: &[Range<u32>; 3],
    ) -> Result<VoxelData, Error> {
        let geometry = self.geometries[exposed.entry]
            .as_ref()
            .expect("a readable image holds its geometry");
        let bytes = self.region_bytes(exposed, time, channel, ranges)?;
        Ok(VoxelData::reinterpret(geometry.fmt.format, &bytes))
    }

    fn region_bytes(
        &self,
        exposed: Exposed,
        time: u32,
        channel: u32,
        ranges: &[Range<u32>; 3],
    ) -> Result<Vec<u8>, Error> {
        let node = &self.nodes[exposed.entry];
        let geometry = self.geometries[exposed.entry]
            .as_ref()
            .expect("a readable image holds its geometry");
        let block = self.blocks[exposed.entry].ok_or_else(|| {
            Error::read(
                &self.path,
                format!(
                    "memory block {} referenced by the XML not found",
                    node.memory_block_id
                ),
            )
        })?;
        let dimensions = [
            ranges[0].end - ranges[0].start,
            ranges[1].end - ranges[1].start,
            ranges[2].end - ranges[2].start,
        ];
        let out_bps = geometry.fmt.format.bytes();
        let voxels = grana_volume::voxel_count(dimensions, out_bps).ok_or_else(|| {
            Error::region(&self.path, "the requested region exceeds the voxel budget")
        })?;
        let total = voxels.checked_mul(out_bps).ok_or_else(|| {
            Error::region(&self.path, "the requested region exceeds the voxel budget")
        })?;
        let mut out = vec![0u8; total];
        let width = dimensions[0] as usize;
        let height = dimensions[1] as usize;
        let row_bytes = width * out_bps;
        match &self.layouts[exposed.entry] {
            Some(layout) => {
                for placement in &layout.placements {
                    let x0 = ranges[0].start.max(placement.x_px);
                    let y0 = ranges[1].start.max(placement.y_px);
                    let x1 = ranges[0].end.min(placement.x_px + geometry.sx);
                    let y1 = ranges[1].end.min(placement.y_px + geometry.sy);
                    if x0 >= x1 || y0 >= y1 {
                        continue;
                    }
                    let local = [
                        (x0 - placement.x_px)..(x1 - placement.x_px),
                        (y0 - placement.y_px)..(y1 - placement.y_px),
                    ];
                    let origin = ((y0 - ranges[1].start) as usize * width
                        + (x0 - ranges[0].start) as usize)
                        * out_bps;
                    self.read_tile_rows(TileRows {
                        block,
                        node,
                        geometry,
                        time,
                        channel,
                        z: ranges[2].clone(),
                        split: exposed.split,
                        tile: placement.index,
                        local: &local,
                        out: &mut out,
                        row_bytes,
                        origin,
                        slice_bytes: width * height * out_bps,
                    })?;
                }
            }
            None => {
                let local = [ranges[0].clone(), ranges[1].clone()];
                self.read_tile_rows(TileRows {
                    block,
                    node,
                    geometry,
                    time,
                    channel,
                    z: ranges[2].clone(),
                    split: exposed.split,
                    tile: 0,
                    local: &local,
                    out: &mut out,
                    row_bytes,
                    origin: 0,
                    slice_bytes: width * height * out_bps,
                })?;
            }
        }
        Ok(out)
    }

    fn read_tile_rows(&self, rows: TileRows<'_>) -> Result<(), Error> {
        let TileRows {
            block,
            node,
            geometry,
            time,
            channel,
            z,
            split,
            tile,
            local,
            out,
            row_bytes,
            origin,
            slice_bytes,
        } = rows;
        let store = &self.stores[block.store];
        let bps = geometry.fmt.stored_bytes;
        let x_inc = node.inc(Axis::X).max(bps);
        let sx = u64::from(geometry.sx);
        let y_inc = node.inc(Axis::Y).max(
            sx.checked_mul(x_inc)
                .ok_or_else(|| Error::read(&self.path, "plane address overflows"))?,
        );
        let width = (local[0].end - local[0].start) as usize;
        let out_bps = geometry.fmt.format.bytes();
        let first_x = u64::from(local[0].start);
        let last_x = u64::from(local[0].end - 1);
        let last_y = u64::from(local[1].end - 1);
        let mut row_stored = vec![
            0u8;
            if x_inc == bps {
                width * bps as usize
            } else {
                bps as usize
            }
        ];
        for (depth_index, depth) in z.enumerate() {
            let base = geometry
                .plane_offset(node, channel, depth, time, split, tile)
                .ok_or_else(|| Error::read(&self.path, "plane address overflows"))?;
            let overflow = || Error::read(&self.path, "plane address overflows");
            let span_y = last_y.checked_mul(y_inc).ok_or_else(&overflow)?;
            let span_x = last_x.checked_mul(x_inc).ok_or_else(&overflow)?;
            let end = base
                .checked_add(span_y)
                .and_then(|at| at.checked_add(span_x))
                .and_then(|at| at.checked_add(bps))
                .ok_or_else(&overflow)?;
            if end > block.data_len {
                return Err(Error::read(
                    &self.path,
                    format!(
                        "plane c={channel} z={depth} t={time} extends past the end of its memory block"
                    ),
                ));
            }
            for (row_index, line) in local[1].clone().enumerate() {
                let row_at = block.data_offset + base + u64::from(line) * y_inc;
                let zero = origin + depth_index * slice_bytes + row_index * row_bytes;
                if x_inc == bps {
                    store.read_into(&mut row_stored, row_at + first_x * bps)?;
                    if geometry.fmt.half {
                        let widened = crate::lif::codec::widen_half(&row_stored);
                        out[zero..zero + widened.len()].copy_from_slice(&widened);
                    } else {
                        out[zero..zero + row_stored.len()].copy_from_slice(&row_stored);
                    }
                    continue;
                }
                for (column, x) in local[0].clone().enumerate() {
                    store.read_into(&mut row_stored, row_at + u64::from(x) * x_inc)?;
                    crate::lif::codec::sample_bytes(
                        &row_stored,
                        geometry.fmt.half,
                        &mut out[zero + column * out_bps..zero + (column + 1) * out_bps],
                    );
                }
            }
        }
        Ok(())
    }
}

fn extent_of(geometry: &Geometry, layout: Option<&Layout>) -> Option<Extent> {
    let (width, height) = match layout {
        Some(layout) => (layout.width, layout.height),
        None => (geometry.sx, geometry.sy),
    };
    Extent::checked(width, height, geometry.size_z)
}

fn scene_name(path: &str, split_label: Option<String>) -> Option<String> {
    let candidate = match split_label {
        Some(label) => format!("{path} [{label}]"),
        None => path.to_string(),
    };
    (!candidate.trim().is_empty()).then_some(candidate)
}

fn sidecar_of(path: &Path) -> Option<PathBuf> {
    let dir = path.parent().unwrap_or_else(|| Path::new("."));
    let stem = path.file_stem()?.to_str()?;
    let want = format!("{stem}.lifext").to_ascii_lowercase();
    std::fs::read_dir(dir)
        .ok()?
        .flatten()
        .map(|entry| entry.path())
        .find(|candidate| {
            candidate.is_file()
                && candidate
                    .file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(|name| name.to_ascii_lowercase() == want)
        })
}

impl Image {
    pub fn open(path: &Path, series: usize) -> Result<Self, Error> {
        let document = Document::open(path)?;
        if series >= document.exposed.len() {
            return Err(Error::region(
                path,
                format!(
                    "the LIF image holds {} scenes and scene {} was requested",
                    document.exposed.len(),
                    series + 1
                ),
            ));
        }
        let exposed = document.exposed[series];
        let node = &document.nodes[exposed.entry];
        if node.flim.is_some() {
            return Err(Error::unsupported(
                path,
                format!(
                    "the FALCON FLIM/TCSPC raw photon data of image '{}' is not decoded",
                    node.path
                ),
            ));
        }
        let shape = document.geometries[exposed.entry]
            .as_ref()
            .expect("a readable image holds its geometry")
            .clone();
        let block = document.blocks[exposed.entry].ok_or_else(|| {
            Error::read(
                path,
                format!(
                    "memory block {} referenced by the XML not found",
                    node.memory_block_id
                ),
            )
        })?;
        let needed = bytes_needed(node, shape.fmt.stored_bytes);
        if block.data_len < needed {
            return Err(Error::read(
                path,
                format!(
                    "image '{}' needs {needed} bytes but its memory block holds {}",
                    node.path, block.data_len
                ),
            ));
        }
        let extent = document.scenes[series].extent();
        let views = geometry::views(node, &shape);
        let mut channels = Vec::with_capacity(views.len());
        for view in &views {
            let mut census = Census::of(extent, shape.size_t);
            let measured = census.measure(None, |time, ranges| {
                document.region_data(exposed, time, view.channel, &ranges)
            })?;
            channels.push(
                ChannelInfo::measured(view.name.clone(), view.tint, measured, shape.fmt.format)
                    .with_illumination(view.illumination),
            );
        }
        let (spacing, calibration) = geometry::spacing_of(node, shape.size_z);
        let pyramid = Pyramid::new(
            vec![Level::new(extent, spacing)],
            1,
            channels,
            shape.size_t,
            geometry::interval_of(node),
            calibration,
        );
        let name = document.scenes[series]
            .name()
            .map(str::to_string)
            .unwrap_or_else(|| dataset_name(path));
        Ok(Self {
            path: path.to_path_buf(),
            name,
            entry: exposed.entry,
            split: exposed.split,
            scenes: document.scenes.clone(),
            pyramid,
            views,
            document,
        })
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn stamp(&self) -> u64 {
        self.document
            .stores
            .iter()
            .fold(grana_file::START, |hash, store| {
                grana_file::mix(hash, store.identity())
            })
    }

    pub fn scenes(&self) -> &[Scene] {
        &self.scenes
    }

    pub fn pyramid(&self) -> &Pyramid {
        &self.pyramid
    }

    pub fn read_region(
        &self,
        time: u32,
        level: usize,
        channel: usize,
        x: Range<u32>,
        y: Range<u32>,
        z: Range<u32>,
    ) -> Result<VoxelData, Error> {
        self.validate(time, level, channel, &x, &y, &z)?;
        let component = self.views[channel].channel;
        let exposed = Exposed {
            entry: self.entry,
            split: self.split,
        };
        self.document
            .region_data(exposed, time, component, &[x, y, z])
    }

    fn validate(
        &self,
        time: u32,
        level: usize,
        channel: usize,
        x: &Range<u32>,
        y: &Range<u32>,
        z: &Range<u32>,
    ) -> Result<(), Error> {
        if level >= self.pyramid.level_count() {
            return Err(Error::region(
                &self.path,
                "the requested resolution level does not exist",
            ));
        }
        if time >= self.pyramid.frame_count() {
            return Err(Error::region(
                &self.path,
                "the requested frame does not exist",
            ));
        }
        if channel >= self.views.len() {
            return Err(Error::region(
                &self.path,
                "the requested channel does not exist",
            ));
        }
        let extent = self.pyramid.level(0).extent();
        let inside = x.start < x.end
            && x.end <= extent.x()
            && y.start < y.end
            && y.end <= extent.y()
            && z.start < z.end
            && z.end <= extent.z();
        if !inside {
            return Err(Error::region(
                &self.path,
                "the region lies outside the image extent",
            ));
        }
        Ok(())
    }
}
