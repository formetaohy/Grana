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
struct Segment {
    store: usize,
    offset: u64,
    start: u64,
    len: u64,
}

enum FrameSource {
    Tiff(Box<crate::tiff::Image>),
    Still {
        path: PathBuf,
        format: crate::lif::still::StillFormat,
    },
}

struct FrameFile {
    source: FrameSource,
    start: u64,
    len: u64,
    planes: Vec<usize>,
    cache: std::sync::Mutex<Option<std::sync::Arc<Vec<u8>>>>,
}

enum Source {
    Block(BlockRef),
    Segments { segments: Vec<Segment>, len: u64 },
    Frames { frames: Vec<FrameFile>, len: u64 },
}

impl Source {
    fn len(&self) -> u64 {
        match self {
            Source::Block(block) => block.data_len,
            Source::Segments { len, .. } | Source::Frames { len, .. } => *len,
        }
    }

    fn remapped(mut self, offset: usize) -> Self {
        match &mut self {
            Source::Block(block) => block.store += offset,
            Source::Segments { segments, .. } => {
                for segment in segments {
                    segment.store += offset;
                }
            }
            Source::Frames { .. } => {}
        }
        self
    }
}

#[derive(Clone, Copy, Debug)]
struct Exposed {
    entry: usize,
    split: u32,
}

type BlockRead<'a> = dyn Fn(u64, &mut [u8]) -> Result<(), Error> + 'a;

struct TileRows<'a> {
    read: &'a BlockRead<'a>,
    block_len: u64,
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
    sources: Vec<Option<Source>>,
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
        if crate::lif::container::starts_container(path) {
            Self::open_container(path)
        } else {
            Self::open_plain(path)
        }
    }

    fn builder(path: &Path) -> Self {
        Self {
            path: path.to_path_buf(),
            stores: Vec::new(),
            nodes: Vec::new(),
            geometries: Vec::new(),
            sources: Vec::new(),
            layouts: Vec::new(),
            exposed: Vec::new(),
            scenes: Vec::new(),
        }
    }

    fn open_container(path: &Path) -> Result<Self, Error> {
        let store = Store::open(crate::error::Format::Lif, path)?;
        let container = Container::open(&store)?;
        let nodes = parse(&container.xml, path)?;
        let mut stores = vec![store];
        let mut extras: Vec<Container> = Vec::new();
        match container.kind {
            Kind::Lif => {
                if let Some(sidecar_path) = sibling_of(path, "lifext") {
                    let sidecar_store = Store::open(crate::error::Format::Lif, &sidecar_path)?;
                    let opened = Container::open(&sidecar_store)?;
                    stores.push(sidecar_store);
                    extras.push(opened);
                }
            }
            Kind::Lifext => {
                let parent = sibling_of(path, "lif").ok_or_else(|| {
                    crate::error::Error::open(
                        crate::error::Format::Lif,
                        path,
                        format!(
                            "the parent LIF file `{}` is missing",
                            path.with_extension("lif").display()
                        ),
                    )
                })?;
                let parent_store = Store::open(crate::error::Format::Lif, &parent)?;
                let opened = Container::open(&parent_store)?;
                stores.push(parent_store);
                extras.push(opened);
            }
            Kind::Lof => {}
        }
        let mut sources = Vec::with_capacity(nodes.len());
        for node in &nodes {
            let located = if node.flim.is_some() && node.memory_block_id.is_empty() {
                None
            } else {
                container
                    .block(&node.memory_block_id)
                    .map(|block| {
                        Source::Block(BlockRef {
                            store: 0,
                            data_offset: block.data_offset,
                            data_len: block.data_len,
                        })
                    })
                    .or_else(|| {
                        extras.iter().enumerate().find_map(|(index, extra)| {
                            extra.block(&node.memory_block_id).map(|block| {
                                Source::Block(BlockRef {
                                    store: index + 1,
                                    data_offset: block.data_offset,
                                    data_len: block.data_len,
                                })
                            })
                        })
                    })
            };
            sources.push(located);
        }
        Self::assemble(path.to_path_buf(), stores, nodes, sources)
    }

    fn assemble(
        path: PathBuf,
        stores: Vec<Store>,
        nodes: Vec<ImageNode>,
        sources: Vec<Option<Source>>,
    ) -> Result<Self, Error> {
        let GeometrySet {
            geometries,
            layouts,
        } = geometries_of(&path, &nodes)?;
        Self::assemble_with(path, stores, nodes, sources, geometries, layouts)
    }

    fn assemble_with(
        path: PathBuf,
        stores: Vec<Store>,
        nodes: Vec<ImageNode>,
        sources: Vec<Option<Source>>,
        geometries: Vec<Option<Geometry>>,
        layouts: Vec<Option<Layout>>,
    ) -> Result<Self, Error> {
        let mut exposed = Vec::new();
        let mut scenes = Vec::new();
        for (entry, node) in nodes.iter().enumerate() {
            if let Some(flim) = &node.flim {
                let extent = Extent::checked(flim.size("X"), flim.size("Y"), flim.size("Z"))
                    .ok_or_else(|| {
                        crate::error::Error::metadata(
                            crate::error::Format::Lif,
                            &path,
                            "the image extent is outside the supported range",
                        )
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
                        crate::error::Error::metadata(
                            crate::error::Format::Lif,
                            &path,
                            "the image extent is outside the supported range",
                        )
                    })?,
                    made.size_c as usize,
                    made.size_t,
                    scene_name(&node.path, made.split_label(split)),
                ));
            }
        }
        Ok(Self {
            path,
            stores,
            nodes,
            geometries,
            sources,
            layouts,
            exposed,
            scenes,
        })
    }

    fn open_plain(path: &Path) -> Result<Self, Error> {
        match extension_lower(path).as_str() {
            "xlif" => Self::open_xlif(path),
            "xlef" | "xlcf" | "xllf" => Self::open_collection(path),
            _ => Err(crate::error::Error::unsupported(
                crate::error::Format::Lif,
                path,
                "the XML file is not a Leica LMS image or collection document",
            )),
        }
    }

    fn open_xlif(path: &Path) -> Result<Self, Error> {
        let text = read_plain_xml(path)?;
        let nodes = parse(&text, path)?;
        let GeometrySet {
            geometries,
            layouts,
        } = geometries_of(path, &nodes)?;
        let dir = path.parent().unwrap_or_else(|| Path::new("."));
        let mut stores: Vec<Store> = Vec::new();
        let mut sources = Vec::with_capacity(nodes.len());
        for (node, geometry) in nodes.iter().zip(&geometries) {
            let source = match (&node.external, geometry) {
                (Some(external), Some(geometry)) => Some(resolve_external(
                    path,
                    dir,
                    external,
                    geometry,
                    node,
                    &mut stores,
                )?),
                (Some(_), None) => {
                    return Err(crate::error::Error::unsupported(
                        crate::error::Format::Lif,
                        path,
                        format!(
                            "the FLIM image '{}' holds external frame references",
                            node.path
                        ),
                    ));
                }
                (None, _) => None,
            };
            sources.push(source);
        }
        Self::assemble_with(
            path.to_path_buf(),
            stores,
            nodes,
            sources,
            geometries,
            layouts,
        )
    }

    fn open_collection(path: &Path) -> Result<Self, Error> {
        let mut document = Self::builder(path);
        let mut visited = std::collections::HashSet::new();
        visited.insert(normalize_path(path));
        document.absorb(path, "", 0, &mut visited)?;
        Ok(document)
    }

    fn absorb(
        &mut self,
        from: &Path,
        prefix: &str,
        depth: usize,
        visited: &mut std::collections::HashSet<PathBuf>,
    ) -> Result<(), Error> {
        if depth > 16 {
            return Err(crate::error::Error::metadata(
                crate::error::Format::Lif,
                from,
                "the LMS reference nesting exceeds 16 levels",
            ));
        }
        let text = read_plain_xml(from)?;
        let (name, references) = crate::lif::xml::references(&text, from)?;
        let own_prefix = match extension_lower(from).as_str() {
            "xlcf" | "xllf" => match name.as_deref().filter(|held| !held.is_empty()) {
                Some(name) => format!("{prefix}{name}/"),
                None => prefix.to_string(),
            },
            _ => prefix.to_string(),
        };
        let dir = from.parent().unwrap_or_else(|| Path::new("."));
        for reference in &references {
            let resolved = resolve_reference(dir, reference, from)?;
            if !resolved.is_file() {
                return Err(crate::error::Error::metadata(
                    crate::error::Format::Lif,
                    from,
                    format!("referenced file `{}` does not exist", resolved.display()),
                ));
            }
            if !visited.insert(normalize_path(&resolved)) {
                return Err(crate::error::Error::metadata(
                    crate::error::Format::Lif,
                    from,
                    format!("reference cycle through `{}`", resolved.display()),
                ));
            }
            match extension_lower(&resolved).as_str() {
                "xlcf" | "xlef" | "xllf" => {
                    self.absorb(&resolved, &own_prefix, depth + 1, visited)?;
                }
                "xlif" | "lif" | "lof" | "lifext" => {
                    let sub = Self::open(&resolved)?;
                    self.merge(sub, &own_prefix);
                }
                _ => {
                    return Err(crate::error::Error::unsupported(
                        crate::error::Format::Lif,
                        from,
                        format!(
                            "referenced file `{}` is not a supported LMS document",
                            resolved.display()
                        ),
                    ));
                }
            }
        }
        Ok(())
    }

    fn merge(&mut self, sub: Document, prefix: &str) {
        let store_offset = self.stores.len();
        let node_offset = self.nodes.len();
        self.stores.extend(sub.stores);
        for mut node in sub.nodes {
            if !prefix.is_empty() {
                node.path = format!("{prefix}{}", node.path);
            }
            self.nodes.push(node);
        }
        self.geometries.extend(sub.geometries);
        self.layouts.extend(sub.layouts);
        for source in sub.sources {
            self.sources
                .push(source.map(|source| source.remapped(store_offset)));
        }
        for exposed in sub.exposed {
            self.exposed.push(Exposed {
                entry: exposed.entry + node_offset,
                split: exposed.split,
            });
        }
        for mut scene in sub.scenes {
            if !prefix.is_empty() {
                scene.name = scene.name.map(|held| format!("{prefix}{held}"));
            }
            self.scenes.push(scene);
        }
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
        let source = self.sources[exposed.entry].as_ref().ok_or_else(|| {
            crate::error::Error::read(
                crate::error::Format::Lif,
                &self.path,
                format!(
                    "memory block {} referenced by the XML not found",
                    node.memory_block_id
                ),
            )
        })?;
        let read: Box<BlockRead<'_>> = match source {
            Source::Block(block) => {
                let store = &self.stores[block.store];
                let base = block.data_offset;
                Box::new(move |offset, out| store.read_into(out, base + offset))
            }
            Source::Segments { segments, .. } => {
                let stores = &self.stores;
                let path = &self.path;
                Box::new(move |offset, out| read_segments(stores, segments, path, offset, out))
            }
            Source::Frames { frames, .. } => {
                let path = &self.path;
                Box::new(move |offset, out| read_frames(frames, path, offset, out))
            }
        };
        let block_len = source.len();
        let dimensions = [
            ranges[0].end - ranges[0].start,
            ranges[1].end - ranges[1].start,
            ranges[2].end - ranges[2].start,
        ];
        let out_bps = geometry.fmt.format.bytes();
        let voxels = grana_volume::voxel_count(dimensions, out_bps).ok_or_else(|| {
            crate::error::Error::region(
                crate::error::Format::Lif,
                &self.path,
                "the requested region exceeds the voxel budget",
            )
        })?;
        let total = voxels.checked_mul(out_bps).ok_or_else(|| {
            crate::error::Error::region(
                crate::error::Format::Lif,
                &self.path,
                "the requested region exceeds the voxel budget",
            )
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
                        read: &*read,
                        block_len,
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
                    read: &*read,
                    block_len,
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
            read,
            block_len,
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
        let bps = geometry.fmt.stored_bytes;
        let x_inc = node.inc(Axis::X).max(bps);
        let sx = u64::from(geometry.sx);
        let y_inc = node.inc(Axis::Y).max(sx.checked_mul(x_inc).ok_or_else(|| {
            crate::error::Error::read(
                crate::error::Format::Lif,
                &self.path,
                "plane address overflows",
            )
        })?);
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
        let envelope_bytes = if x_inc == bps {
            0
        } else {
            usize::try_from((last_x - first_x) * x_inc + bps).map_err(|_| {
                crate::error::Error::read(
                    crate::error::Format::Lif,
                    &self.path,
                    "plane address overflows",
                )
            })?
        };
        let mut envelope = vec![0u8; envelope_bytes];
        for (depth_index, depth) in z.enumerate() {
            let base = geometry
                .plane_offset(node, channel, depth, time, split, tile)
                .ok_or_else(|| {
                    crate::error::Error::read(
                        crate::error::Format::Lif,
                        &self.path,
                        "plane address overflows",
                    )
                })?;
            let overflow = || {
                crate::error::Error::read(
                    crate::error::Format::Lif,
                    &self.path,
                    "plane address overflows",
                )
            };
            let span_y = last_y.checked_mul(y_inc).ok_or_else(&overflow)?;
            let span_x = last_x.checked_mul(x_inc).ok_or_else(&overflow)?;
            let end = base
                .checked_add(span_y)
                .and_then(|at| at.checked_add(span_x))
                .and_then(|at| at.checked_add(bps))
                .ok_or_else(&overflow)?;
            if end > block_len {
                return Err(crate::error::Error::read(
                    crate::error::Format::Lif,
                    &self.path,
                    format!(
                        "plane c={channel} z={depth} t={time} extends past the end of its memory block"
                    ),
                ));
            }
            for (row_index, line) in local[1].clone().enumerate() {
                let row_at = base + u64::from(line) * y_inc;
                let zero = origin + depth_index * slice_bytes + row_index * row_bytes;
                if x_inc == bps {
                    read(row_at + first_x * bps, &mut row_stored)?;
                    if geometry.fmt.half {
                        let widened = crate::lif::codec::widen_half(&row_stored);
                        out[zero..zero + widened.len()].copy_from_slice(&widened);
                    } else {
                        out[zero..zero + row_stored.len()].copy_from_slice(&row_stored);
                    }
                    continue;
                }
                let envelope_start = row_at + first_x * x_inc;
                read(envelope_start, &mut envelope)?;
                for (column, x) in local[0].clone().enumerate() {
                    let at = u64::from(x - local[0].start) * x_inc;
                    let at = usize::try_from(at).map_err(|_| {
                        crate::error::Error::read(
                            crate::error::Format::Lif,
                            &self.path,
                            "plane address overflows",
                        )
                    })?;
                    let sample = envelope.get(at..at + bps as usize).ok_or_else(|| {
                        crate::error::Error::read(
                            crate::error::Format::Lif,
                            &self.path,
                            "plane address overflows",
                        )
                    })?;
                    crate::lif::codec::sample_bytes(
                        sample,
                        geometry.fmt.half,
                        &mut out[zero + column * out_bps..zero + (column + 1) * out_bps],
                    );
                }
            }
        }
        Ok(())
    }
}

struct GeometrySet {
    geometries: Vec<Option<Geometry>>,
    layouts: Vec<Option<Layout>>,
}

fn geometries_of(path: &Path, nodes: &[ImageNode]) -> Result<GeometrySet, Error> {
    let mut geometries = Vec::with_capacity(nodes.len());
    let mut layouts = Vec::with_capacity(nodes.len());
    for node in nodes {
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
    Ok(GeometrySet {
        geometries,
        layouts,
    })
}

fn read_plain_xml(path: &Path) -> Result<String, Error> {
    let bytes = std::fs::read(path).map_err(|error| {
        crate::error::Error::open(crate::error::Format::Lif, path, error.to_string())
    })?;
    if bytes.len() > (64 << 20) {
        return Err(crate::error::Error::metadata(
            crate::error::Format::Lif,
            path,
            "the XML document exceeds 64 MiB",
        ));
    }
    crate::lif::container::plain_xml(&bytes).ok_or_else(|| {
        crate::error::Error::metadata(
            crate::error::Format::Lif,
            path,
            "the XML document is not valid UTF-8 or UTF-16 text",
        )
    })
}

fn extension_lower(path: &Path) -> String {
    path.extension()
        .map(|ext| ext.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default()
}

fn percent_decode(value: &str) -> Vec<u8> {
    let bytes = value.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0usize;
    while index < bytes.len() {
        if bytes[index] == b'%'
            && index + 2 < bytes.len()
            && let Ok(hex) = std::str::from_utf8(&bytes[index + 1..index + 3])
            && let Ok(decoded) = u8::from_str_radix(hex, 16)
        {
            out.push(decoded);
            index += 3;
        } else {
            out.push(bytes[index]);
            index += 1;
        }
    }
    out
}

#[cfg(unix)]
fn component(bytes: &[u8], reference: &str, path: &Path) -> Result<std::ffi::OsString, Error> {
    use std::os::unix::ffi::OsStrExt;

    let _ = (reference, path);
    Ok(std::ffi::OsStr::from_bytes(bytes).to_os_string())
}

#[cfg(not(unix))]
fn component(bytes: &[u8], reference: &str, path: &Path) -> Result<std::ffi::OsString, Error> {
    match std::str::from_utf8(bytes) {
        Ok(text) => Ok(std::ffi::OsString::from(text)),
        Err(_) => Err(crate::error::Error::metadata(
            crate::error::Format::Lif,
            path,
            format!(
                "the reference `{reference}` percent-decodes to bytes that are not valid UTF-8"
            ),
        )),
    }
}

fn resolve_reference(dir: &Path, reference: &str, path: &Path) -> Result<PathBuf, Error> {
    let mut out = dir.to_path_buf();
    let mut components = Vec::new();
    let mut current = Vec::new();
    for byte in percent_decode(reference) {
        if byte == b'/' || byte == b'\\' {
            components.push(std::mem::take(&mut current));
        } else {
            current.push(byte);
        }
    }
    components.push(current);
    for part in components {
        match part.as_slice() {
            b"" | b"." => {}
            b".." => {
                out.pop();
            }
            bytes => out.push(component(bytes, reference, path)?),
        }
    }
    Ok(out)
}

fn normalize_path(path: &Path) -> PathBuf {
    if let Ok(canonical) = path.canonicalize() {
        return canonical;
    }
    let mut out = PathBuf::new();
    for part in path.to_string_lossy().replace('\\', "/").split('/') {
        match part {
            "" | "." => {}
            ".." => {
                out.pop();
            }
            other => out.push(other),
        }
    }
    out
}

fn resolve_external(
    path: &Path,
    dir: &Path,
    external: &crate::lif::xml::External,
    geometry: &Geometry,
    node: &ImageNode,
    stores: &mut Vec<Store>,
) -> Result<Source, Error> {
    use crate::lif::xml::External;
    match external {
        External::Blocks(refs) => blocks_source(path, dir, refs, geometry, node, stores),
        External::Frames(refs) => frames_source(path, dir, refs, geometry, node),
    }
}

fn blocks_source(
    path: &Path,
    dir: &Path,
    refs: &[crate::lif::xml::FrameRef],
    geometry: &Geometry,
    node: &ImageNode,
    stores: &mut Vec<Store>,
) -> Result<Source, Error> {
    let mut segments = Vec::with_capacity(refs.len());
    let mut cursor = 0u64;
    for reference in refs {
        if !reference.file.to_ascii_lowercase().ends_with(".lof") {
            return Err(crate::error::Error::unsupported(
                crate::error::Format::Lif,
                path,
                format!(
                    "external Block reference `{}` is not a LOF file",
                    reference.file
                ),
            ));
        }
        let resolved = resolve_reference(dir, &reference.file, path)?;
        if !resolved.is_file() {
            return Err(crate::error::Error::metadata(
                crate::error::Format::Lif,
                path,
                format!(
                    "referenced LOF file `{}` does not exist",
                    resolved.display()
                ),
            ));
        }
        let store = Store::open(crate::error::Format::Lif, &resolved)?;
        let container = Container::open(&store)?;
        if container.kind != Kind::Lof {
            return Err(crate::error::Error::metadata(
                crate::error::Format::Lif,
                path,
                format!(
                    "referenced Block file `{}` is not a LOF object file",
                    resolved.display()
                ),
            ));
        }
        let block = container.blocks.first().ok_or_else(|| {
            crate::error::Error::metadata(
                crate::error::Format::Lif,
                path,
                format!(
                    "referenced LOF file `{}` holds no payload block",
                    resolved.display()
                ),
            )
        })?;
        let len = reference.size.unwrap_or(block.data_len);
        if len > block.data_len {
            return Err(crate::error::Error::metadata(
                crate::error::Format::Lif,
                path,
                format!(
                    "the segment of `{}` declares {len} bytes but its payload holds {}",
                    resolved.display(),
                    block.data_len
                ),
            ));
        }
        let start = reference.offset.unwrap_or(cursor);
        cursor = start.checked_add(len).ok_or_else(|| {
            crate::error::Error::metadata(
                crate::error::Format::Lif,
                path,
                "the external segment offsets overflow",
            )
        })?;
        segments.push(Segment {
            store: stores.len(),
            offset: block.data_offset,
            start,
            len,
        });
        stores.push(store);
    }
    segments.sort_by_key(|segment| segment.start);
    let mut expect = 0u64;
    for segment in &segments {
        if segment.start != expect {
            return Err(crate::error::Error::metadata(
                crate::error::Format::Lif,
                path,
                format!(
                    "the external segments of image '{}' leave a gap at logical offset {} (the next segment starts at {})",
                    node.path, expect, segment.start
                ),
            ));
        }
        expect += segment.len;
    }
    let needed = bytes_needed(node, geometry.fmt.stored_bytes);
    if expect < needed {
        return Err(crate::error::Error::metadata(
            crate::error::Format::Lif,
            path,
            format!(
                "image '{}' needs {needed} bytes but its external segments hold {expect}",
                node.path
            ),
        ));
    }
    Ok(Source::Segments {
        segments,
        len: expect,
    })
}

fn frames_source(
    path: &Path,
    dir: &Path,
    refs: &[crate::lif::xml::FrameRef],
    geometry: &Geometry,
    node: &ImageNode,
) -> Result<Source, Error> {
    use crate::lif::still::StillFormat;

    fn kind_of(file: &str) -> Option<StillFormat> {
        let lower = file.to_ascii_lowercase();
        if lower.ends_with(".png") {
            Some(StillFormat::Png)
        } else if lower.ends_with(".jpg") || lower.ends_with(".jpeg") {
            Some(StillFormat::Jpeg)
        } else if lower.ends_with(".bmp") {
            Some(StillFormat::Bmp)
        } else {
            None
        }
    }

    let first = &refs[0];
    let first_resolved = resolve_reference(dir, &first.file, path)?;
    if !first_resolved.is_file() {
        return Err(crate::error::Error::metadata(
            crate::error::Format::Lif,
            path,
            format!(
                "referenced frame file `{}` does not exist",
                first_resolved.display()
            ),
        ));
    }
    let lower = first.file.to_ascii_lowercase();
    let is_tiff = lower.ends_with(".tif") || lower.ends_with(".tiff");
    let still_kind = (!is_tiff).then(|| kind_of(&first.file)).flatten();
    if !is_tiff && still_kind.is_none() {
        return Err(crate::error::Error::unsupported(
            crate::error::Format::Lif,
            path,
            format!(
                "external Frame reference `{}` is not a TIFF, PNG, JPEG or BMP file",
                first.file
            ),
        ));
    }
    let stored_bps = geometry.fmt.stored_bytes;
    let plane_bytes = u64::from(geometry.sx)
        .checked_mul(u64::from(geometry.sy))
        .and_then(|value| value.checked_mul(stored_bps))
        .ok_or_else(|| {
            crate::error::Error::metadata(
                crate::error::Format::Lif,
                path,
                "the external frame size overflows",
            )
        })?;
    let tiles = u64::from(geometry.mosaic.max(1));
    let overflow = || {
        crate::error::Error::metadata(
            crate::error::Format::Lif,
            path,
            "the external frame count overflows",
        )
    };

    let (mut first_image, first_components, first_sample_bytes) = if is_tiff {
        let image = crate::tiff::Image::open(&first_resolved, 0).map_err(|error| {
            crate::error::Error::metadata(
                crate::error::Format::Lif,
                path,
                format!("referenced frame `{}`: {error}", first_resolved.display()),
            )
        })?;
        let components = image.pyramid().channel_count();
        let sample = image.pyramid().channels()[0].format().bytes();
        (Some(image), components, sample)
    } else {
        let (width, height, components, sample) =
            crate::lif::still::probe(&first_resolved, still_kind.expect("classified"), path)?;
        if width != geometry.sx || height != geometry.sy {
            return Err(crate::error::Error::metadata(
                crate::error::Format::Lif,
                path,
                format!(
                    "referenced frame `{}` measures {width} by {height} instead of {} by {}",
                    first_resolved.display(),
                    geometry.sx,
                    geometry.sy
                ),
            ));
        }
        (None, components, sample)
    };
    let rgb = first_components == 3
        && geometry.size_c == 3
        && node.channels.len() == 3
        && geometry.lambda == 1;
    if rgb && geometry.fmt.half {
        return Err(crate::error::Error::unsupported(
            crate::error::Format::Lif,
            path,
            format!(
                "image '{}' holds half samples in external RGB frames",
                node.path
            ),
        ));
    }
    let planes: Vec<usize> = if rgb {
        let tagged = node
            .channels
            .iter()
            .map(|channel| match channel.channel_tag {
                1 => Some(0usize),
                2 => Some(1),
                3 => Some(2),
                _ => None,
            })
            .collect::<Option<Vec<usize>>>();
        let tagged = tagged.filter(|plane| {
            let mut sorted = plane.clone();
            sorted.sort_unstable();
            sorted == [0, 1, 2]
        });
        let mut order = (0..3u32).collect::<Vec<u32>>();
        order.sort_by_key(|channel| {
            geometry
                .plane_offset(node, *channel, 0, 0, 0, 0)
                .unwrap_or(u64::MAX)
        });
        order
            .iter()
            .map(|channel| match &tagged {
                Some(tagged) => tagged[*channel as usize],
                None => *channel as usize,
            })
            .collect()
    } else {
        vec![0]
    };
    let segment_len = plane_bytes * planes.len() as u64;
    let segments_total = u64::from(geometry.size_z)
        .checked_mul(tiles)
        .and_then(|value| value.checked_mul(u64::from(geometry.size_t)))
        .and_then(|value| value.checked_mul(u64::from(geometry.split_count)))
        .and_then(|value| {
            if rgb {
                Some(value)
            } else {
                value.checked_mul(u64::from(geometry.size_c))
            }
        })
        .ok_or_else(overflow)?;
    if refs.len() as u64 != segments_total {
        return Err(crate::error::Error::metadata(
            crate::error::Format::Lif,
            path,
            format!(
                "image '{}' declares {segments_total} external frames but holds {} references",
                node.path,
                refs.len()
            ),
        ));
    }
    let all_offsets = refs.iter().all(|reference| reference.offset.is_some());
    let any_offset = refs.iter().any(|reference| reference.offset.is_some());
    if any_offset && !all_offsets {
        return Err(crate::error::Error::metadata(
            crate::error::Format::Lif,
            path,
            format!(
                "image '{}' mixes external frames with and without offsets",
                node.path
            ),
        ));
    }
    if geometry.split_count > 1 && !all_offsets {
        return Err(crate::error::Error::metadata(
            crate::error::Format::Lif,
            path,
            format!(
                "image '{}' holds split axes over external frames without offsets",
                node.path
            ),
        ));
    }
    let sequential_start = |index: usize| -> Result<u64, Error> {
        let z_count = u64::from(geometry.size_z.max(1));
        let t_count = u64::from(geometry.size_t.max(1));
        let mut rest = index as u64;
        let z = (rest % z_count) as u32;
        rest /= z_count;
        let tile = (rest % tiles) as u32;
        rest /= tiles;
        let t = (rest % t_count) as u32;
        rest /= t_count;
        if rgb {
            let mut starts = (0..3u32)
                .map(|channel| geometry.plane_offset(node, channel, z, t, 0, tile))
                .collect::<Option<Vec<u64>>>()
                .ok_or_else(overflow)?;
            starts.sort_unstable();
            for pair in starts.windows(2) {
                if pair[0] + plane_bytes != pair[1] {
                    return Err(crate::error::Error::unsupported(
                        crate::error::Format::Lif,
                        path,
                        format!(
                            "image '{}' holds RGB external frames whose channel planes are not contiguous",
                            node.path
                        ),
                    ));
                }
            }
            Ok(starts[0])
        } else {
            let channel = rest as u32;
            geometry
                .plane_offset(node, channel, z, t, 0, tile)
                .ok_or_else(overflow)
        }
    };
    let mut starts = Vec::with_capacity(refs.len());
    for (index, reference) in refs.iter().enumerate() {
        if let Some(size) = reference.size
            && size != segment_len
        {
            return Err(crate::error::Error::metadata(
                crate::error::Format::Lif,
                path,
                format!(
                    "external frame `{}` declares {size} bytes but its segment holds {segment_len}",
                    reference.file
                ),
            ));
        }
        starts.push(reference.offset.unwrap_or(0));
        if !all_offsets {
            starts[index] = sequential_start(index)?;
        }
        let _ = first_sample_bytes;
    }
    let mut tiling = starts.clone();
    tiling.sort_unstable();
    let total_len = segments_total
        .checked_mul(segment_len)
        .ok_or_else(overflow)?;
    let contiguous = tiling
        .iter()
        .enumerate()
        .all(|(index, start)| *start == index as u64 * segment_len)
        && total_len == segments_total * segment_len;
    if !contiguous {
        return Err(crate::error::Error::metadata(
            crate::error::Format::Lif,
            path,
            format!(
                "the external frames of image '{}' do not tile its pixel storage",
                node.path
            ),
        ));
    }
    let mut frames = Vec::with_capacity(refs.len());
    for (index, reference) in refs.iter().enumerate() {
        let resolved = resolve_reference(dir, &reference.file, path)?;
        if !resolved.is_file() {
            return Err(crate::error::Error::metadata(
                crate::error::Format::Lif,
                path,
                format!(
                    "referenced frame file `{}` does not exist",
                    resolved.display()
                ),
            ));
        }
        let source = if is_tiff {
            let image = match (index == 0).then(|| first_image.take()).flatten() {
                Some(image) => image,
                None => crate::tiff::Image::open(&resolved, 0).map_err(|error| {
                    crate::error::Error::metadata(
                        crate::error::Format::Lif,
                        path,
                        format!("referenced frame `{}`: {error}", resolved.display()),
                    )
                })?,
            };
            let pyramid = image.pyramid();
            let extent = pyramid.level(0).extent();
            let channels_ok = if rgb {
                pyramid.channel_count() == 3
                    && pyramid
                        .channels()
                        .iter()
                        .all(|channel| channel.format() == geometry.fmt.format)
            } else {
                pyramid.channel_count() == 1
                    && (pyramid.channels()[0].format() == geometry.fmt.format
                        || (geometry.fmt.half
                            && pyramid.channels()[0].format() == grana_volume::VoxelFormat::U16))
            };
            if extent.x() != geometry.sx || extent.y() != geometry.sy || !channels_ok {
                return Err(crate::error::Error::metadata(
                    crate::error::Format::Lif,
                    path,
                    format!(
                        "referenced frame `{}` does not match the {} by {} image '{}'",
                        resolved.display(),
                        geometry.sx,
                        geometry.sy,
                        node.path
                    ),
                ));
            }
            FrameSource::Tiff(Box::new(image))
        } else {
            let format = still_kind.expect("classified");
            let (width, height, components, sample) =
                crate::lif::still::probe(&resolved, format, path)?;
            let components_ok = if rgb {
                components == 3
            } else {
                components == 1 || components == 3
            };
            if width != geometry.sx
                || height != geometry.sy
                || !components_ok
                || sample as u64 != stored_bps
            {
                return Err(crate::error::Error::metadata(
                    crate::error::Format::Lif,
                    path,
                    format!(
                        "referenced frame `{}` does not match the {} by {} image '{}'",
                        resolved.display(),
                        geometry.sx,
                        geometry.sy,
                        node.path
                    ),
                ));
            }
            FrameSource::Still {
                path: resolved,
                format,
            }
        };
        frames.push(FrameFile {
            source,
            start: starts[index],
            len: segment_len,
            planes: planes.clone(),
            cache: std::sync::Mutex::new(None),
        });
    }
    Ok(Source::Frames {
        len: total_len,
        frames,
    })
}

fn read_segments(
    stores: &[Store],
    segments: &[Segment],
    path: &Path,
    mut offset: u64,
    out: &mut [u8],
) -> Result<(), Error> {
    let mut filled = 0usize;
    while filled < out.len() {
        let Some(segment) = segments
            .iter()
            .find(|segment| offset >= segment.start && offset < segment.start + segment.len)
        else {
            return Err(crate::error::Error::read(
                crate::error::Format::Lif,
                path,
                format!("the external segment assembly has a gap at logical offset {offset}"),
            ));
        };
        let within = offset - segment.start;
        let count = ((segment.len - within) as usize).min(out.len() - filled);
        stores[segment.store]
            .read_into(&mut out[filled..filled + count], segment.offset + within)?;
        filled += count;
        offset += count as u64;
    }
    Ok(())
}

fn voxel_bytes(data: &VoxelData) -> Vec<u8> {
    match data {
        VoxelData::U8(v) => v.clone(),
        VoxelData::U16(v) => bytemuck::cast_slice(v).to_vec(),
        VoxelData::U32(v) => bytemuck::cast_slice(v).to_vec(),
        VoxelData::U64(v) => bytemuck::cast_slice(v).to_vec(),
        VoxelData::I8(v) => bytemuck::cast_slice(v).to_vec(),
        VoxelData::I16(v) => bytemuck::cast_slice(v).to_vec(),
        VoxelData::I32(v) => bytemuck::cast_slice(v).to_vec(),
        VoxelData::I64(v) => bytemuck::cast_slice(v).to_vec(),
        VoxelData::F32(v) => bytemuck::cast_slice(v).to_vec(),
        VoxelData::F64(v) => bytemuck::cast_slice(v).to_vec(),
    }
}

fn frame_bytes(frame: &FrameFile, path: &Path) -> Result<std::sync::Arc<Vec<u8>>, Error> {
    if let Some(bytes) = frame
        .cache
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .as_ref()
    {
        return Ok(std::sync::Arc::clone(bytes));
    }
    let decoded = match &frame.source {
        FrameSource::Tiff(image) => {
            let extent = image.pyramid().level(0).extent();
            let mut bytes = Vec::with_capacity(frame.len as usize);
            for plane in &frame.planes {
                let data = image
                    .read_region(0, 0, *plane, 0..extent.x(), 0..extent.y(), 0..1)
                    .map_err(|error| {
                        crate::error::Error::read(
                            crate::error::Format::Lif,
                            path,
                            error.to_string(),
                        )
                    })?;
                bytes.extend(voxel_bytes(&data));
            }
            bytes
        }
        FrameSource::Still { path: file, format } => {
            let image = crate::lif::still::decode(file, *format, path)?;
            let stride = image.components * image.sample_bytes;
            let mut bytes = Vec::with_capacity(
                frame.planes.len()
                    * image.width as usize
                    * image.height as usize
                    * image.sample_bytes,
            );
            for plane in &frame.planes {
                for pixel in 0..(image.width * image.height) as usize {
                    let at = pixel * stride + plane * image.sample_bytes;
                    bytes.extend_from_slice(&image.data[at..at + image.sample_bytes]);
                }
            }
            bytes
        }
    };
    if decoded.len() as u64 != frame.len {
        return Err(crate::error::Error::read(
            crate::error::Format::Lif,
            path,
            format!(
                "the external frame decodes to {} bytes instead of its segment size {}",
                decoded.len(),
                frame.len
            ),
        ));
    }
    let bytes = std::sync::Arc::new(decoded);
    *frame
        .cache
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(std::sync::Arc::clone(&bytes));
    Ok(bytes)
}

fn read_frames(
    frames: &[FrameFile],
    path: &Path,
    mut offset: u64,
    out: &mut [u8],
) -> Result<(), Error> {
    let mut filled = 0usize;
    while filled < out.len() {
        let Some(frame) = frames
            .iter()
            .find(|frame| offset >= frame.start && offset < frame.start + frame.len)
        else {
            return Err(crate::error::Error::read(
                crate::error::Format::Lif,
                path,
                format!("the external frame assembly has a gap at logical offset {offset}"),
            ));
        };
        let bytes = frame_bytes(frame, path)?;
        let within = (offset - frame.start) as usize;
        let count = ((frame.len as usize) - within).min(out.len() - filled);
        out[filled..filled + count].copy_from_slice(&bytes[within..within + count]);
        filled += count;
        offset += count as u64;
    }
    Ok(())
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

fn sibling_of(path: &Path, extension: &str) -> Option<PathBuf> {
    let dir = path.parent().unwrap_or_else(|| Path::new("."));
    let stem = path.file_stem()?.to_str()?;
    let want = format!("{stem}.{extension}").to_ascii_lowercase();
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
            return Err(crate::error::Error::region(
                crate::error::Format::Lif,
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
            return Err(crate::error::Error::unsupported(
                crate::error::Format::Lif,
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
        let held = document.sources[exposed.entry]
            .as_ref()
            .map(Source::len)
            .ok_or_else(|| {
                crate::error::Error::read(
                    crate::error::Format::Lif,
                    path,
                    format!(
                        "memory block {} referenced by the XML not found",
                        node.memory_block_id
                    ),
                )
            })?;
        let needed = bytes_needed(node, shape.fmt.stored_bytes);
        if held < needed {
            return Err(crate::error::Error::read(
                crate::error::Format::Lif,
                path,
                format!(
                    "image '{}' needs {needed} bytes but its pixel storage holds {held}",
                    node.path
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
            return Err(crate::error::Error::region(
                crate::error::Format::Lif,
                &self.path,
                "the requested resolution level does not exist",
            ));
        }
        if time >= self.pyramid.frame_count() {
            return Err(crate::error::Error::region(
                crate::error::Format::Lif,
                &self.path,
                "the requested frame does not exist",
            ));
        }
        if channel >= self.views.len() {
            return Err(crate::error::Error::region(
                crate::error::Format::Lif,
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
            return Err(crate::error::Error::region(
                crate::error::Format::Lif,
                &self.path,
                "the region lies outside the image extent",
            ));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn percent_decode_keeps_multi_byte_sequences_as_bytes() {
        assert_eq!(percent_decode("plane%20A"), b"plane A".to_vec());
        assert_eq!(
            percent_decode("%c3%a9tude.lof"),
            "étude.lof".as_bytes().to_vec()
        );
        assert_eq!(percent_decode("%ff%fe"), vec![0xff, 0xfe]);
        assert_eq!(percent_decode("%zz%2"), b"%zz%2".to_vec());
    }

    #[test]
    fn resolve_reference_preserves_percent_decoded_utf8_names() {
        let dir = Path::new("root").join("nested");
        let origin = Path::new("root/nested/document.xlef");
        let resolved = resolve_reference(&dir, "%c3%a9tude%20scan.lof", origin)
            .expect("a valid UTF-8 reference resolves");
        let expected = dir.join("étude scan.lof");
        assert_eq!(resolved, expected);
    }

    #[test]
    fn resolve_reference_normalizes_dot_segments_byte_exactly() {
        let dir = Path::new("root").join("nested");
        let origin = Path::new("root/nested/document.xlef");
        let resolved = resolve_reference(&dir, "..%2fshared%5cframe%2etif", origin)
            .expect("a dotted reference resolves");
        let expected = Path::new("root").join("shared").join("frame.tif");
        assert_eq!(resolved, expected);
    }

    #[cfg(not(unix))]
    #[test]
    fn invalid_utf8_references_error_instead_of_lossy_replacement() {
        let dir = Path::new("root");
        let origin = Path::new("root/document.xlef");
        let error = match resolve_reference(dir, "scan%ff%fe.lof", origin) {
            Ok(_) => panic!("an invalid UTF-8 reference resolves"),
            Err(error) => error,
        };
        let detail = error.to_string();
        assert!(
            detail.contains("scan%ff%fe.lof"),
            "the error quotes the original reference: {detail}"
        );
        assert!(
            !detail.contains('\u{fffd}'),
            "the error never contains replacement characters: {detail}"
        );
    }

    #[cfg(unix)]
    #[test]
    fn invalid_utf8_references_resolve_to_exact_bytes() {
        use std::os::unix::ffi::OsStrExt;

        let dir = Path::new("root");
        let origin = Path::new("root/document.xlef");
        let resolved = resolve_reference(dir, "scan%ff%fe.lof", origin)
            .expect("a byte-exact reference resolves on unix");
        assert_eq!(resolved.as_os_str().as_bytes(), b"root/scan\xff\xfe.lof");
    }
}
