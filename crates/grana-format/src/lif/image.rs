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

struct FrameFile {
    image: crate::tiff::Image,
    start: u64,
    len: u64,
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
        let store = Store::open(path)?;
        let container = Container::open(&store)?;
        let nodes = parse(&container.xml, path)?;
        let mut stores = vec![store];
        let mut extras: Vec<Container> = Vec::new();
        match container.kind {
            Kind::Lif => {
                if let Some(sidecar_path) = sibling_of(path, "lifext") {
                    let sidecar_store = Store::open(&sidecar_path)?;
                    let opened = Container::open(&sidecar_store)?;
                    stores.push(sidecar_store);
                    extras.push(opened);
                }
            }
            Kind::Lifext => {
                let parent = sibling_of(path, "lif").ok_or_else(|| {
                    Error::open(
                        path,
                        format!(
                            "the parent LIF file `{}` is missing",
                            path.with_extension("lif").display()
                        ),
                    )
                })?;
                let parent_store = Store::open(&parent)?;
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
                        Error::metadata(&path, "the image extent is outside the supported range")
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
                        Error::metadata(&path, "the image extent is outside the supported range")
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
            _ => Err(Error::unsupported(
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
                    return Err(Error::unsupported(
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
            return Err(Error::metadata(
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
            let resolved = resolve_reference(dir, reference);
            if !resolved.is_file() {
                return Err(Error::metadata(
                    from,
                    format!("referenced file `{}` does not exist", resolved.display()),
                ));
            }
            if !visited.insert(normalize_path(&resolved)) {
                return Err(Error::metadata(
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
                    return Err(Error::unsupported(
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
            Error::read(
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
            if end > block_len {
                return Err(Error::read(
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
                for (column, x) in local[0].clone().enumerate() {
                    read(row_at + u64::from(x) * x_inc, &mut row_stored)?;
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
    let bytes = std::fs::read(path).map_err(|error| Error::open(path, error.to_string()))?;
    if bytes.len() > (64 << 20) {
        return Err(Error::metadata(path, "the XML document exceeds 64 MiB"));
    }
    crate::lif::container::plain_xml(&bytes)
        .ok_or_else(|| Error::metadata(path, "the XML document is not valid UTF-8 or UTF-16 text"))
}

fn extension_lower(path: &Path) -> String {
    path.extension()
        .map(|ext| ext.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default()
}

fn percent_decode(value: &str) -> String {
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
    String::from_utf8_lossy(&out).into_owned()
}

fn resolve_reference(dir: &Path, reference: &str) -> PathBuf {
    let decoded = percent_decode(reference);
    let mut out = dir.to_path_buf();
    for part in decoded.replace('\\', "/").split('/') {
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
            return Err(Error::unsupported(
                path,
                format!(
                    "external Block reference `{}` is not a LOF file",
                    reference.file
                ),
            ));
        }
        let resolved = resolve_reference(dir, &reference.file);
        if !resolved.is_file() {
            return Err(Error::metadata(
                path,
                format!(
                    "referenced LOF file `{}` does not exist",
                    resolved.display()
                ),
            ));
        }
        let store = Store::open(&resolved)?;
        let container = Container::open(&store)?;
        if container.kind != Kind::Lof {
            return Err(Error::metadata(
                path,
                format!(
                    "referenced Block file `{}` is not a LOF object file",
                    resolved.display()
                ),
            ));
        }
        let block = container.blocks.first().ok_or_else(|| {
            Error::metadata(
                path,
                format!(
                    "referenced LOF file `{}` holds no payload block",
                    resolved.display()
                ),
            )
        })?;
        let len = reference.size.unwrap_or(block.data_len);
        if len > block.data_len {
            return Err(Error::metadata(
                path,
                format!(
                    "the segment of `{}` declares {len} bytes but its payload holds {}",
                    resolved.display(),
                    block.data_len
                ),
            ));
        }
        let start = reference.offset.unwrap_or(cursor);
        cursor = start
            .checked_add(len)
            .ok_or_else(|| Error::metadata(path, "the external segment offsets overflow"))?;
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
            return Err(Error::metadata(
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
        return Err(Error::metadata(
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
    if geometry.split_count != 1 {
        return Err(Error::unsupported(
            path,
            format!(
                "image '{}' holds split axes over external TIFF frames",
                node.path
            ),
        ));
    }
    if geometry.fmt.half {
        return Err(Error::unsupported(
            path,
            format!(
                "image '{}' holds half samples in external TIFF frames",
                node.path
            ),
        ));
    }
    let bps = u64::try_from(geometry.fmt.format.bytes()).expect("a sample width fits u64");
    let plane_bytes = u64::from(geometry.sx)
        .checked_mul(u64::from(geometry.sy))
        .and_then(|v| v.checked_mul(bps))
        .ok_or_else(|| Error::metadata(path, "the external frame size overflows"))?;
    let total_planes = u64::from(geometry.size_z)
        .checked_mul(u64::from(geometry.mosaic.max(1)))
        .and_then(|v| v.checked_mul(u64::from(geometry.size_t)))
        .and_then(|v| v.checked_mul(u64::from(geometry.size_c)))
        .ok_or_else(|| Error::metadata(path, "the external frame count overflows"))?;
    if refs.len() as u64 != total_planes {
        return Err(Error::metadata(
            path,
            format!(
                "image '{}' declares {total_planes} external frames but holds {} references",
                node.path,
                refs.len()
            ),
        ));
    }
    let any_offset = refs.iter().any(|reference| reference.offset.is_some());
    let mut frames = Vec::with_capacity(refs.len());
    for (index, reference) in refs.iter().enumerate() {
        let lowered = reference.file.to_ascii_lowercase();
        if !lowered.ends_with(".tif") && !lowered.ends_with(".tiff") {
            return Err(Error::unsupported(
                path,
                format!(
                    "external Frame reference `{}` is not a TIFF file",
                    reference.file
                ),
            ));
        }
        if let Some(size) = reference.size
            && size != plane_bytes
        {
            return Err(Error::metadata(
                path,
                format!(
                    "external frame `{}` declares {size} bytes but a plane holds {plane_bytes}",
                    reference.file
                ),
            ));
        }
        let start = index as u64 * plane_bytes;
        if any_offset && reference.offset != Some(start) {
            return Err(Error::metadata(
                path,
                format!(
                    "external frame `{}` starts at {:?} instead of {start}",
                    reference.file, reference.offset
                ),
            ));
        }
        let resolved = resolve_reference(dir, &reference.file);
        if !resolved.is_file() {
            return Err(Error::metadata(
                path,
                format!(
                    "referenced frame file `{}` does not exist",
                    resolved.display()
                ),
            ));
        }
        let image = crate::tiff::Image::open(&resolved, 0).map_err(|error| {
            Error::metadata(
                path,
                format!("referenced frame `{}`: {error}", resolved.display()),
            )
        })?;
        let pyramid = image.pyramid();
        let extent = pyramid.level(0).extent();
        if extent.x() != geometry.sx
            || extent.y() != geometry.sy
            || pyramid.channel_count() != 1
            || pyramid.channels()[0].format() != geometry.fmt.format
        {
            return Err(Error::metadata(
                path,
                format!(
                    "referenced frame `{}` does not match the {} by {} {} image '{}'",
                    resolved.display(),
                    geometry.sx,
                    geometry.sy,
                    geometry.fmt.format.bytes(),
                    node.path
                ),
            ));
        }
        frames.push(FrameFile {
            image,
            start,
            len: plane_bytes,
            cache: std::sync::Mutex::new(None),
        });
    }
    Ok(Source::Frames {
        len: plane_bytes * refs.len() as u64,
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
            return Err(Error::read(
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
    let extent = frame.image.pyramid().level(0).extent();
    let data = frame
        .image
        .read_region(0, 0, 0, 0..extent.x(), 0..extent.y(), 0..1)
        .map_err(|error| Error::read(path, error.to_string()))?;
    let bytes = std::sync::Arc::new(voxel_bytes(&data));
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
            return Err(Error::read(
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
        let held = document.sources[exposed.entry]
            .as_ref()
            .map(Source::len)
            .ok_or_else(|| {
                Error::read(
                    path,
                    format!(
                        "memory block {} referenced by the XML not found",
                        node.memory_block_id
                    ),
                )
            })?;
        let needed = bytes_needed(node, shape.fmt.stored_bytes);
        if held < needed {
            return Err(Error::read(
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
