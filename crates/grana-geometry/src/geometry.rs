use std::io::{Read, Seek, SeekFrom};
use std::sync::Arc;

use glam::Vec3;
use grana_base::codec::Encoder;
use grana_core::Stretch;
use grana_store::{Decode, Error, Page, RangeReader, SpillStore, SpilledWriter, StoreId, Stored};

use crate::packed::{
    GeometryGroup, MeshProbe, PackedMesh, PackedVertex, UNIT, decode_normal, encode_normal,
    quantize,
};
use crate::reframe::Reframe;

pub fn write_blob<T: Decode>(stored: &Stored<T>, writer: &mut Encoder<'_>) {
    match stored {
        Stored::Resident(payload) => match usize::try_from(payload.stored_bytes()) {
            Ok(length) if u32::try_from(length).is_ok() => {
                writer.blob_from_writer(length, &mut |sink| payload.encode_to(sink));
            }
            Ok(_) => writer.fail("a stored blob holds fewer than four billion bytes"),
            Err(_) => writer.fail("the resident geometry fits in memory"),
        },
        Stored::Paged(page) => match page.source() {
            Ok(Some((length, mut source))) if u32::try_from(length).is_ok() => {
                writer.blob_from(length as usize, &mut source);
            }
            Ok(Some(_)) => writer.fail("a stored blob holds fewer than four billion bytes"),
            Ok(None) => writer.fail("the paged geometry keeps its bytes"),
            Err(error) => writer.fail(&error.to_string()),
        },
    }
}

const GROUP_BYTES: usize = 6 * size_of::<f32>() + 4 * size_of::<u32>() + size_of::<u8>();
const VERTEX_BYTES: usize = 5 * size_of::<u16>();
const VERTEX_CHUNK: usize = 8192;

struct SectionLayout {
    vertices_at: u64,
    narrow_at: u64,
    wide_at: u64,
    length: u64,
    vertices: usize,
    narrow: usize,
    wide: usize,
}

fn sections(groups: &[GeometryGroup]) -> SectionLayout {
    let vertices = groups
        .iter()
        .map(|group| group.vertex_count() as usize)
        .sum();
    let narrow = groups
        .iter()
        .filter(|group| !group.wide())
        .map(|group| group.index_count() as usize)
        .sum();
    let wide = groups
        .iter()
        .filter(|group| group.wide())
        .map(|group| group.index_count() as usize)
        .sum();
    let vertices_at = (size_of::<u32>() + groups.len() * GROUP_BYTES + size_of::<u32>()) as u64;
    let narrow_at = vertices_at + (vertices * VERTEX_BYTES) as u64 + size_of::<u32>() as u64;
    let wide_at = narrow_at + (narrow * size_of::<u16>()) as u64 + size_of::<u32>() as u64;
    let length = wide_at + (wide * size_of::<u32>()) as u64;
    SectionLayout {
        vertices_at,
        narrow_at,
        wide_at,
        length,
        vertices,
        narrow,
        wide,
    }
}

fn write_group(encoder: &mut Encoder<'_>, group: GeometryGroup) {
    for value in group.min().iter().chain(&group.scale()) {
        encoder.f32(*value);
    }
    encoder.u32(group.first_vertex());
    encoder.u32(group.vertex_count());
    encoder.u32(group.first_index());
    encoder.u32(group.index_count());
    encoder.u8(u8::from(group.wide()));
}

fn copy_range<S: Read + Seek>(
    source: &mut S,
    at: u64,
    length: u64,
    encoder: &mut Encoder<'_>,
) -> bool {
    if source.seek(SeekFrom::Start(at)).is_err() {
        return false;
    }
    let mut buffer = [0u8; 256 * 1024];
    let mut left = length;
    while left > 0 {
        let take = (left.min(buffer.len() as u64)) as usize;
        if source.read_exact(&mut buffer[..take]).is_err() {
            return false;
        }
        encoder.raw(&buffer[..take]);
        left -= take as u64;
    }
    true
}

fn cast_section(
    memory: &Option<Arc<PackedMesh>>,
    source: &mut Option<(u64, RangeReader)>,
    stored: &Stored<PackedMesh>,
    encoder: &mut Encoder<'_>,
    at: u64,
    length: u64,
    bytes: impl Fn(&PackedMesh) -> &[u8],
) -> bool {
    match (memory, stored) {
        (Some(mesh), Stored::Resident(_)) => {
            encoder.raw(bytes(mesh));
            true
        }
        (None, Stored::Paged(_)) => match source {
            Some((_, reader)) => copy_range(reader, at, length, encoder),
            None => false,
        },
        _ => false,
    }
}

struct SpanSource<'a> {
    memory: Option<Arc<PackedMesh>>,
    source: Option<(u64, RangeReader)>,
    stored: &'a Stored<PackedMesh>,
    vertices_at: u64,
    narrow_at: u64,
    wide_at: u64,
}

impl<'a> SpanSource<'a> {
    fn opened(geometry: &'a MeshGeometry) -> Result<Self, Error> {
        let layout = sections(&geometry.probe.groups);
        Ok(Self {
            memory: match &geometry.stored {
                Stored::Resident(payload) => Some(Arc::clone(payload)),
                Stored::Paged(_) => None,
            },
            source: match &geometry.stored {
                Stored::Paged(page) => page.seekable_source()?,
                Stored::Resident(_) => None,
            },
            stored: &geometry.stored,
            vertices_at: layout.vertices_at,
            narrow_at: layout.narrow_at,
            wide_at: layout.wide_at,
        })
    }

    fn vertices(&mut self, encoder: &mut Encoder<'_>, group: &GeometryGroup) -> bool {
        let first = group.first_vertex() as usize * VERTEX_BYTES;
        let length = group.vertex_count() as usize * VERTEX_BYTES;
        cast_section(
            &self.memory,
            &mut self.source,
            self.stored,
            encoder,
            self.vertices_at + first as u64,
            length as u64,
            |mesh| &bytemuck::cast_slice(mesh.vertices())[first..first + length],
        )
    }

    fn narrow(&mut self, encoder: &mut Encoder<'_>, group: &GeometryGroup) -> bool {
        if group.wide() {
            return true;
        }
        let first = group.first_index() as usize * size_of::<u16>();
        let length = group.index_count() as usize * size_of::<u16>();
        cast_section(
            &self.memory,
            &mut self.source,
            self.stored,
            encoder,
            self.narrow_at + first as u64,
            length as u64,
            |mesh| &bytemuck::cast_slice(mesh.narrow())[first..first + length],
        )
    }

    fn wide(&mut self, encoder: &mut Encoder<'_>, group: &GeometryGroup) -> bool {
        if !group.wide() {
            return true;
        }
        let first = group.first_index() as usize * size_of::<u32>();
        let length = group.index_count() as usize * size_of::<u32>();
        cast_section(
            &self.memory,
            &mut self.source,
            self.stored,
            encoder,
            self.wide_at + first as u64,
            length as u64,
            |mesh| &bytemuck::cast_slice(mesh.wide())[first..first + length],
        )
    }
}

fn take_vertices<'a, S: Read>(
    source: &mut S,
    left: usize,
    buffer: &'a mut [u8],
) -> Option<&'a [PackedVertex]> {
    let count = left.min(VERTEX_CHUNK);
    let bytes = count * VERTEX_BYTES;
    source.read_exact(&mut buffer[..bytes]).ok()?;
    bytemuck::try_cast_slice(&buffer[..bytes]).ok()
}

fn dequantized(group: &GeometryGroup, vertex: PackedVertex) -> [f32; 3] {
    [0, 1, 2]
        .map(|axis| group.min()[axis] + f32::from(vertex.position()[axis]) * group.scale()[axis])
}

fn scaled_vertices<S: Read + Seek>(
    source: &mut S,
    at: u64,
    count: usize,
    gradient: glam::Mat3,
    encoder: &mut Encoder<'_>,
) -> bool {
    if source.seek(SeekFrom::Start(at)).is_err() {
        return false;
    }
    let mut buffer = [0u8; VERTEX_CHUNK * VERTEX_BYTES];
    let mut out: Vec<PackedVertex> = Vec::with_capacity(VERTEX_CHUNK);
    let mut left = count;
    while left > 0 {
        let Some(packed) = take_vertices(source, left, &mut buffer) else {
            return false;
        };
        let read = packed.len();
        out.clear();
        out.extend(packed.iter().map(|vertex| {
            let normal = gradient * Vec3::from(decode_normal(vertex.normal()));
            PackedVertex::new(vertex.position(), encode_normal(normal.to_array()))
        }));
        encoder.raw(bytemuck::cast_slice(&out));
        left -= read;
    }
    true
}

fn warp_groups<S: Read + Seek>(
    source: &mut S,
    at: u64,
    old: &[GeometryGroup],
    reframe: &Reframe<'_>,
) -> Option<Vec<GeometryGroup>> {
    source.seek(SeekFrom::Start(at)).ok()?;
    let mut buffer = [0u8; VERTEX_CHUNK * VERTEX_BYTES];
    let mut groups = Vec::with_capacity(old.len());
    for group in old {
        let mut min = [f32::INFINITY; 3];
        let mut max = [f32::NEG_INFINITY; 3];
        let mut left = group.vertex_count() as usize;
        while left > 0 {
            let packed = take_vertices(source, left, &mut buffer)?;
            let read = packed.len();
            for vertex in packed {
                let moved = reframe.point(dequantized(group, *vertex));
                assert!(
                    moved.iter().all(|value| value.is_finite()),
                    "a rebased mesh stays at finite positions"
                );
                for axis in 0..3 {
                    min[axis] = min[axis].min(moved[axis]);
                    max[axis] = max[axis].max(moved[axis]);
                }
            }
            left -= read;
        }
        let extent = [0, 1, 2].map(|axis| max[axis] - min[axis]);
        let scale = [0, 1, 2].map(|axis| match extent[axis] > 0.0 {
            true => extent[axis] / UNIT,
            false => 0.0,
        });
        groups.push(GeometryGroup::new(
            min,
            scale,
            group.first_vertex(),
            group.vertex_count(),
            group.first_index(),
            group.index_count(),
            group.wide(),
        ));
    }
    Some(groups)
}

fn warped_vertices<S: Read + Seek>(
    source: &mut S,
    at: u64,
    old: &[GeometryGroup],
    new: &[GeometryGroup],
    reframe: &Reframe<'_>,
    encoder: &mut Encoder<'_>,
) -> bool {
    if source.seek(SeekFrom::Start(at)).is_err() {
        return false;
    }
    let mut buffer = [0u8; VERTEX_CHUNK * VERTEX_BYTES];
    let mut out: Vec<PackedVertex> = Vec::with_capacity(VERTEX_CHUNK);
    for (old_group, new_group) in old.iter().zip(new) {
        let probe =
            crate::reframe::normal_probe([0, 1, 2].map(|axis| old_group.scale()[axis] * UNIT));
        let mut left = old_group.vertex_count() as usize;
        while left > 0 {
            let Some(packed) = take_vertices(source, left, &mut buffer) else {
                return false;
            };
            let read = packed.len();
            out.clear();
            out.extend(packed.iter().map(|vertex| {
                let point = dequantized(old_group, *vertex);
                let moved = reframe.point(point);
                let normal = reframe.normal(point, decode_normal(vertex.normal()), probe);
                PackedVertex::new(
                    [0, 1, 2].map(|axis| {
                        quantize(moved[axis], new_group.min()[axis], new_group.scale()[axis])
                    }),
                    encode_normal(normal),
                )
            }));
            encoder.raw(bytemuck::cast_slice(&out));
            left -= read;
        }
    }
    true
}

fn streamed_mesh(writer: SpilledWriter, probe: MeshProbe) -> Result<MeshGeometry, Error> {
    let store = writer.store();
    let id = writer.finish::<PackedMesh>()?;
    Ok(MeshGeometry {
        stored: Stored::from_spill(&store, id),
        probe,
    })
}

pub struct GroupMeasure {
    pub positions: Vec<[f32; 3]>,
    pub triangles: Vec<[u32; 3]>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Section {
    Vertices,
    Narrow,
    Wide,
}

fn old_vertices(groups: &[crate::packed::GeometryGroup]) -> usize {
    groups
        .iter()
        .map(|group| group.vertex_count() as usize)
        .sum()
}

fn old_narrow(groups: &[crate::packed::GeometryGroup]) -> usize {
    groups
        .iter()
        .filter(|group| !group.wide())
        .map(|group| group.index_count() as usize)
        .sum()
}

fn skip_bytes<S: Read>(source: &mut S, mut count: usize) -> bool {
    let mut buffer = [0u8; 256 * 1024];
    while count > 0 {
        let take = count.min(buffer.len());
        if source.read_exact(&mut buffer[..take]).is_err() {
            return false;
        }
        count -= take;
    }
    true
}

fn copy_kept<S: Read>(
    source: &mut S,
    encoder: &mut Encoder<'_>,
    keep: &[bool],
    old: &[crate::packed::GeometryGroup],
    stride: usize,
    section: Section,
) -> Option<usize> {
    let mut buffer = [0u8; 256 * 1024];
    let mut cursor = 0usize;
    for (object, group) in old.iter().enumerate() {
        if !keep[object] {
            continue;
        }
        let (first, count) = match section {
            Section::Vertices => (group.first_vertex(), group.vertex_count()),
            Section::Narrow if !group.wide() => (group.first_index(), group.index_count()),
            Section::Wide if group.wide() => (group.first_index(), group.index_count()),
            _ => continue,
        };
        let first = first as usize;
        if first < cursor {
            return None;
        }
        if first > cursor && !skip_bytes(source, (first - cursor) * stride) {
            return None;
        }
        let mut left = count as usize * stride;
        while left > 0 {
            let take = left.min(buffer.len());
            if source.read_exact(&mut buffer[..take]).is_err() {
                return None;
            }
            encoder.raw(&buffer[..take]);
            left -= take;
        }
        cursor = first + count as usize;
    }
    Some(cursor)
}

pub struct Geometry<T> {
    stored: Stored<T>,
}

pub struct MeshGeometry {
    stored: Stored<PackedMesh>,
    probe: MeshProbe,
}

impl MeshGeometry {
    pub fn resident(payload: PackedMesh) -> Self {
        let probe = MeshProbe::of(&payload);
        Self {
            stored: Stored::resident(payload),
            probe,
        }
    }

    pub fn paged(store: &Arc<SpillStore>, payload: PackedMesh) -> Result<Self, Error> {
        let probe = MeshProbe::of(&payload);
        Ok(Self {
            stored: Stored::paged(store, payload)?,
            probe,
        })
    }

    pub fn spilled(writer: SpilledWriter) -> Result<Self, Error> {
        let mut source = writer.reader();
        let probe = PackedMesh::probe_reader(&mut source).ok_or(Error::Corrupt)?;
        let store = writer.store();
        let id = writer.commit::<PackedMesh>()?;
        Ok(Self {
            stored: Stored::from_spill(&store, id),
            probe,
        })
    }

    pub fn probe(&self) -> &MeshProbe {
        &self.probe
    }

    pub fn load(&self) -> Result<Arc<PackedMesh>, Error> {
        self.stored.load()
    }

    pub fn bytes(&self) -> Result<u64, Error> {
        self.stored.bytes()
    }

    pub fn write_blob(&self, writer: &mut Encoder<'_>) {
        write_blob(&self.stored, writer);
    }

    pub fn replace(&self, payload: PackedMesh) -> Result<Self, Error> {
        let probe = MeshProbe::of(&payload);
        Ok(Self {
            stored: self.stored.replace(payload)?,
            probe,
        })
    }

    pub fn without(&self, object: usize) -> Result<Option<Self>, Error> {
        if object >= self.probe.objects {
            return Ok(None);
        }
        let mut keep = vec![true; self.probe.objects];
        keep[object] = false;
        self.retain(&keep).map(Some)
    }

    pub fn retain(&self, keep: &[bool]) -> Result<Self, Error> {
        assert_eq!(
            keep.len(),
            self.probe.objects,
            "the kept objects cover every packed object"
        );
        if keep.iter().all(|kept| *kept) {
            return Ok(self.clone());
        }
        match &self.stored {
            Stored::Resident(payload) => self.replace(payload.retain(keep)),
            Stored::Paged(page) => {
                let kept = Arc::clone(page);
                self.retain_spilled(&kept, keep)
            }
        }
    }

    fn retain_spilled(&self, page: &Arc<Page<PackedMesh>>, keep: &[bool]) -> Result<Self, Error> {
        let old = &self.probe.groups;
        let mut groups = Vec::with_capacity(old.len());
        let mut vertices = 0usize;
        let mut narrow = 0usize;
        let mut wide = 0usize;
        let mut triangles = 0usize;
        for (object, group) in old.iter().enumerate() {
            if !keep[object] {
                continue;
            }
            triangles += group.index_count() as usize / 3;
            let first_index = if group.wide() {
                let first = wide;
                wide += group.index_count() as usize;
                first
            } else {
                let first = narrow;
                narrow += group.index_count() as usize;
                first
            };
            groups.push(crate::packed::GeometryGroup::new(
                group.min(),
                group.scale(),
                vertices as u32,
                group.vertex_count(),
                first_index as u32,
                group.index_count(),
                group.wide(),
            ));
            vertices += group.vertex_count() as usize;
        }
        let length = 4 * size_of::<u32>()
            + groups.len() * GROUP_BYTES
            + vertices * VERTEX_BYTES
            + narrow * size_of::<u16>()
            + wide * size_of::<u32>();
        let Some((_, mut source)) = page.source()? else {
            return Err(Error::Corrupt);
        };
        let mut writer = page.store().spill_writer(length as u64)?;
        let mut copied = true;
        {
            let mut encoder = Encoder::writer(&mut writer);
            encoder.count(groups.len());
            for group in &groups {
                for value in group.min().iter().chain(&group.scale()) {
                    encoder.f32(*value);
                }
                encoder.u32(group.first_vertex());
                encoder.u32(group.vertex_count());
                encoder.u32(group.first_index());
                encoder.u32(group.index_count());
                encoder.u8(u8::from(group.wide()));
            }
            copied &= skip_bytes(
                &mut source,
                size_of::<u32>() + old.len() * GROUP_BYTES + size_of::<u32>(),
            );
            encoder.count(vertices);
            let head = copied.then(|| {
                copy_kept(
                    &mut source,
                    &mut encoder,
                    keep,
                    old,
                    VERTEX_BYTES,
                    Section::Vertices,
                )
            });
            copied &= head.is_some_and(|cursor| {
                cursor.is_some_and(|at| {
                    skip_bytes(
                        &mut source,
                        (old_vertices(old) - at) * VERTEX_BYTES + size_of::<u32>(),
                    )
                })
            });
            encoder.count(narrow);
            let head = copied.then(|| {
                copy_kept(
                    &mut source,
                    &mut encoder,
                    keep,
                    old,
                    size_of::<u16>(),
                    Section::Narrow,
                )
            });
            copied &= head.is_some_and(|cursor| {
                cursor.is_some_and(|at| {
                    skip_bytes(
                        &mut source,
                        (old_narrow(old) - at) * size_of::<u16>() + size_of::<u32>(),
                    )
                })
            });
            encoder.count(wide);
            let head = copied.then(|| {
                copy_kept(
                    &mut source,
                    &mut encoder,
                    keep,
                    old,
                    size_of::<u32>(),
                    Section::Wide,
                )
            });
            copied &= head.flatten().is_some();
            copied &= encoder.fault().is_none();
        }
        if !copied {
            return Err(Error::Corrupt);
        }
        let store = writer.store();
        let id = writer.finish::<PackedMesh>()?;
        Ok(Self {
            stored: Stored::from_spill(&store, id),
            probe: MeshProbe {
                objects: groups.len(),
                triangles,
                groups: Arc::from(groups),
            },
        })
    }

    pub fn edited(&self, edits: &[(usize, Option<&MeshGeometry>)]) -> Result<Self, Error> {
        assert!(
            edits.iter().all(|(object, _)| *object < self.probe.objects),
            "an edited packed mesh names its own objects"
        );
        let mut table: Vec<Option<Option<&MeshGeometry>>> = vec![None; self.probe.objects];
        for (object, mesh) in edits {
            if table[*object].is_none() {
                table[*object] = Some(*mesh);
            }
        }
        if table.iter().all(|entry| entry.is_none()) {
            return Ok(self.clone());
        }
        let mut groups = Vec::new();
        let mut kept: Vec<usize> = Vec::new();
        let mut sources: Vec<GeometryGroup> = Vec::new();
        let mut vertices = 0usize;
        let mut narrow = 0usize;
        let mut wide = 0usize;
        let mut triangles = 0usize;
        for (object, group) in self.probe.groups.iter().enumerate() {
            let source = match table[object] {
                Some(None) => continue,
                Some(Some(replacement)) => {
                    assert_eq!(
                        replacement.probe.objects, 1,
                        "an edited object is replaced by one packed object"
                    );
                    &replacement.probe.groups[0]
                }
                None => group,
            };
            triangles += source.index_count() as usize / 3;
            let first_index = if source.wide() {
                let first = wide;
                wide += source.index_count() as usize;
                first
            } else {
                let first = narrow;
                narrow += source.index_count() as usize;
                first
            };
            groups.push(GeometryGroup::new(
                source.min(),
                source.scale(),
                u32::try_from(vertices).map_err(|_| Error::Corrupt)?,
                source.vertex_count(),
                u32::try_from(first_index).map_err(|_| Error::Corrupt)?,
                source.index_count(),
                source.wide(),
            ));
            vertices += source.vertex_count() as usize;
            kept.push(object);
            sources.push(*source);
        }
        let resident = |geometry: &MeshGeometry| matches!(geometry.stored, Stored::Resident(_));
        let all_resident = resident(self)
            && table.iter().all(|entry| match entry {
                Some(Some(replacement)) => resident(replacement),
                _ => true,
            });
        if all_resident {
            let payload = self.stored.load()?;
            let mut replacements = Vec::new();
            for (object, entry) in table.iter().enumerate() {
                if let Some(mesh) = entry {
                    replacements.push((object, mesh.map(|mesh| mesh.stored.load()).transpose()?));
                }
            }
            let refs = replacements
                .iter()
                .map(|(object, mesh)| (*object, mesh.as_deref()))
                .collect::<Vec<_>>();
            return self.replace(payload.edited(&refs));
        }
        let store = match &self.stored {
            Stored::Paged(page) => page.store(),
            Stored::Resident(_) => table
                .iter()
                .filter_map(|entry| match entry {
                    Some(Some(replacement)) => match &replacement.stored {
                        Stored::Paged(page) => Some(page.store()),
                        Stored::Resident(_) => None,
                    },
                    _ => None,
                })
                .next()
                .ok_or(Error::Corrupt)?,
        };
        let mut base = SpanSource::opened(self)?;
        let mut replacements: Vec<Option<SpanSource<'_>>> = Vec::new();
        replacements.resize_with(table.len(), || None);
        for (object, entry) in table.iter().enumerate() {
            if let Some(Some(replacement)) = entry {
                replacements[object] = Some(SpanSource::opened(replacement)?);
            }
        }
        let layout = sections(&groups);
        let mut writer = store.spill_writer(layout.length)?;
        let mut copied = true;
        {
            let mut encoder = Encoder::writer(&mut writer);
            encoder.count(groups.len());
            for group in &groups {
                write_group(&mut encoder, *group);
            }
            encoder.count(layout.vertices);
            for (object, group) in kept.iter().zip(&sources) {
                copied &= match table[*object] {
                    Some(Some(_)) => replacements[*object]
                        .as_mut()
                        .expect("a replaced object opens its source")
                        .vertices(&mut encoder, group),
                    _ => base.vertices(&mut encoder, group),
                };
            }
            encoder.count(layout.narrow);
            for (object, group) in kept.iter().zip(&sources) {
                copied &= match table[*object] {
                    Some(Some(_)) => replacements[*object]
                        .as_mut()
                        .expect("a replaced object opens its source")
                        .narrow(&mut encoder, group),
                    _ => base.narrow(&mut encoder, group),
                };
            }
            encoder.count(layout.wide);
            for (object, group) in kept.iter().zip(&sources) {
                copied &= match table[*object] {
                    Some(Some(_)) => replacements[*object]
                        .as_mut()
                        .expect("a replaced object opens its source")
                        .wide(&mut encoder, group),
                    _ => base.wide(&mut encoder, group),
                };
            }
            copied &= encoder.fault().is_none();
        }
        if !copied {
            return Err(Error::Corrupt);
        }
        streamed_mesh(
            writer,
            MeshProbe {
                objects: groups.len(),
                triangles,
                groups: Arc::from(groups),
            },
        )
    }

    pub fn scaled(&self, stretch: Stretch) -> Result<Self, Error> {
        match &self.stored {
            Stored::Resident(payload) => self.replace(payload.scaled(stretch)),
            Stored::Paged(page) => self.scaled_spilled(page, stretch),
        }
    }

    fn scaled_spilled(
        &self,
        page: &Arc<Page<PackedMesh>>,
        stretch: Stretch,
    ) -> Result<Self, Error> {
        let factor = stretch.axes();
        let groups = self
            .probe
            .groups
            .iter()
            .map(|group| {
                GeometryGroup::new(
                    [0, 1, 2].map(|axis| group.min()[axis] * factor[axis]),
                    [0, 1, 2].map(|axis| group.scale()[axis] * factor[axis]),
                    group.first_vertex(),
                    group.vertex_count(),
                    group.first_index(),
                    group.index_count(),
                    group.wide(),
                )
            })
            .collect::<Vec<_>>();
        let layout = sections(&groups);
        let Some((_, mut source)) = page.seekable_source()? else {
            return Err(Error::Corrupt);
        };
        let mut writer = page.store().spill_writer(layout.length)?;
        let mut copied = true;
        {
            let mut encoder = Encoder::writer(&mut writer);
            encoder.count(groups.len());
            for group in &groups {
                write_group(&mut encoder, *group);
            }
            encoder.count(layout.vertices);
            copied &= scaled_vertices(
                &mut source,
                layout.vertices_at,
                layout.vertices,
                stretch.gradient(),
                &mut encoder,
            );
            encoder.count(layout.narrow);
            copied &= copy_range(
                &mut source,
                layout.narrow_at,
                (layout.narrow * size_of::<u16>()) as u64,
                &mut encoder,
            );
            encoder.count(layout.wide);
            copied &= copy_range(
                &mut source,
                layout.wide_at,
                (layout.wide * size_of::<u32>()) as u64,
                &mut encoder,
            );
            copied &= encoder.fault().is_none();
        }
        if !copied {
            return Err(Error::Corrupt);
        }
        streamed_mesh(
            writer,
            MeshProbe {
                objects: groups.len(),
                triangles: self.probe.triangles,
                groups: Arc::from(groups),
            },
        )
    }

    pub fn rebased(&self, reframe: &Reframe<'_>) -> Result<Self, Error> {
        match &self.stored {
            Stored::Resident(payload) => self.replace(payload.rebased(reframe)),
            Stored::Paged(page) => self.rebased_spilled(page, reframe),
        }
    }

    fn rebased_spilled(
        &self,
        page: &Arc<Page<PackedMesh>>,
        reframe: &Reframe<'_>,
    ) -> Result<Self, Error> {
        let old = &self.probe.groups;
        let layout = sections(old);
        let Some((_, mut source)) = page.seekable_source()? else {
            return Err(Error::Corrupt);
        };
        let groups = match reframe.shift() {
            Some(delta) => old
                .iter()
                .map(|group| {
                    GeometryGroup::new(
                        [0, 1, 2].map(|axis| group.min()[axis] + delta[axis]),
                        group.scale(),
                        group.first_vertex(),
                        group.vertex_count(),
                        group.first_index(),
                        group.index_count(),
                        group.wide(),
                    )
                })
                .collect::<Vec<_>>(),
            None => {
                warp_groups(&mut source, layout.vertices_at, old, reframe).ok_or(Error::Corrupt)?
            }
        };
        let mut writer = page.store().spill_writer(layout.length)?;
        let mut copied = true;
        {
            let mut encoder = Encoder::writer(&mut writer);
            encoder.count(groups.len());
            for group in &groups {
                write_group(&mut encoder, *group);
            }
            encoder.count(layout.vertices);
            copied &= match reframe.shift() {
                Some(_) => copy_range(
                    &mut source,
                    layout.vertices_at,
                    (layout.vertices * VERTEX_BYTES) as u64,
                    &mut encoder,
                ),
                None => warped_vertices(
                    &mut source,
                    layout.vertices_at,
                    old,
                    &groups,
                    reframe,
                    &mut encoder,
                ),
            };
            encoder.count(layout.narrow);
            copied &= copy_range(
                &mut source,
                layout.narrow_at,
                (layout.narrow * size_of::<u16>()) as u64,
                &mut encoder,
            );
            encoder.count(layout.wide);
            copied &= copy_range(
                &mut source,
                layout.wide_at,
                (layout.wide * size_of::<u32>()) as u64,
                &mut encoder,
            );
            copied &= encoder.fault().is_none();
        }
        if !copied {
            return Err(Error::Corrupt);
        }
        streamed_mesh(
            writer,
            MeshProbe {
                objects: groups.len(),
                triangles: self.probe.triangles,
                groups: Arc::from(groups),
            },
        )
    }

    pub fn measure_group(&self, object: usize) -> Result<GroupMeasure, Error> {
        let group = self
            .probe
            .groups
            .get(object)
            .copied()
            .ok_or(Error::Corrupt)?;
        match &self.stored {
            Stored::Resident(payload) => {
                let first = group.first_vertex() as usize;
                let positions = (0..group.vertex_count() as usize)
                    .map(|vertex| dequantized(&group, payload.vertices()[first + vertex]))
                    .collect();
                let triangles = (0..group.index_count() as usize / 3)
                    .map(|triangle| payload.triangle_vertices(object, triangle))
                    .collect();
                Ok(GroupMeasure {
                    positions,
                    triangles,
                })
            }
            Stored::Paged(page) => {
                let Some((_, mut source)) = page.seekable_source()? else {
                    return Err(Error::Corrupt);
                };
                let layout = sections(&self.probe.groups);
                let vertices_at =
                    layout.vertices_at + u64::from(group.first_vertex()) * VERTEX_BYTES as u64;
                if source.seek(SeekFrom::Start(vertices_at)).is_err() {
                    return Err(Error::Corrupt);
                }
                let mut positions = Vec::with_capacity(group.vertex_count() as usize);
                let mut buffer = [0u8; VERTEX_CHUNK * VERTEX_BYTES];
                let mut left = group.vertex_count() as usize;
                while left > 0 {
                    let Some(packed) = take_vertices(&mut source, left, &mut buffer) else {
                        return Err(Error::Corrupt);
                    };
                    let read = packed.len();
                    positions.extend(packed.iter().map(|vertex| dequantized(&group, *vertex)));
                    left -= read;
                }
                let count = group.index_count() as usize;
                let triangles = if group.wide() {
                    let at =
                        layout.wide_at + u64::from(group.first_index()) * size_of::<u32>() as u64;
                    if source.seek(SeekFrom::Start(at)).is_err() {
                        return Err(Error::Corrupt);
                    }
                    let mut bytes = vec![0u8; count * size_of::<u32>()];
                    source.read_exact(&mut bytes).map_err(|_| Error::Corrupt)?;
                    bytemuck::cast_slice::<u8, u32>(&bytes)
                        .as_chunks::<3>()
                        .0
                        .iter()
                        .map(|triangle| [triangle[0], triangle[1], triangle[2]])
                        .collect()
                } else {
                    let at =
                        layout.narrow_at + u64::from(group.first_index()) * size_of::<u16>() as u64;
                    if source.seek(SeekFrom::Start(at)).is_err() {
                        return Err(Error::Corrupt);
                    }
                    let mut bytes = vec![0u8; count * size_of::<u16>()];
                    source.read_exact(&mut bytes).map_err(|_| Error::Corrupt)?;
                    bytemuck::cast_slice::<u8, u16>(&bytes)
                        .as_chunks::<3>()
                        .0
                        .iter()
                        .map(|triangle| {
                            [
                                u32::from(triangle[0]),
                                u32::from(triangle[1]),
                                u32::from(triangle[2]),
                            ]
                        })
                        .collect()
                };
                Ok(GroupMeasure {
                    positions,
                    triangles,
                })
            }
        }
    }

    pub fn merge(&self, other: &Self) -> Result<Self, Error> {
        if other.probe.objects == 0 {
            return Ok(self.clone());
        }
        if self.probe.objects == 0 {
            return Ok(other.clone());
        }
        match (&self.stored, &other.stored) {
            (Stored::Resident(left), Stored::Resident(right)) => self.replace(left.merge(right)?),
            _ => {
                let store = match (&self.stored, &other.stored) {
                    (Stored::Paged(page), _) | (_, Stored::Paged(page)) => page.store(),
                    (Stored::Resident(_), Stored::Resident(_)) => {
                        unreachable!("resident pairs merge in memory")
                    }
                };
                self.merge_spilled(other, &store)
            }
        }
    }

    fn merge_spilled(&self, other: &Self, store: &Arc<SpillStore>) -> Result<Self, Error> {
        let left = sections(&self.probe.groups);
        let right = sections(&other.probe.groups);
        let base_vertex = u32::try_from(left.vertices).map_err(|_| Error::Corrupt)?;
        let base_narrow = u32::try_from(left.narrow).map_err(|_| Error::Corrupt)?;
        let base_wide = u32::try_from(left.wide).map_err(|_| Error::Corrupt)?;
        let mut groups = Vec::with_capacity(self.probe.groups.len() + other.probe.groups.len());
        groups.extend_from_slice(&self.probe.groups);
        for group in other.probe.groups.iter() {
            groups.push(GeometryGroup::new(
                group.min(),
                group.scale(),
                group
                    .first_vertex()
                    .checked_add(base_vertex)
                    .ok_or(Error::Corrupt)?,
                group.vertex_count(),
                group
                    .first_index()
                    .checked_add(if group.wide() { base_wide } else { base_narrow })
                    .ok_or(Error::Corrupt)?,
                group.index_count(),
                group.wide(),
            ));
        }
        let layout = sections(&groups);
        let left_memory = match &self.stored {
            Stored::Resident(payload) => Some(Arc::clone(payload)),
            Stored::Paged(_) => None,
        };
        let right_memory = match &other.stored {
            Stored::Resident(payload) => Some(Arc::clone(payload)),
            Stored::Paged(_) => None,
        };
        let mut left_source = match &self.stored {
            Stored::Paged(page) => page.seekable_source()?,
            Stored::Resident(_) => None,
        };
        let mut right_source = match &other.stored {
            Stored::Paged(page) => page.seekable_source()?,
            Stored::Resident(_) => None,
        };
        let mut writer = store.spill_writer(layout.length)?;
        let mut copied = true;
        {
            let mut encoder = Encoder::writer(&mut writer);
            encoder.count(groups.len());
            for group in &groups {
                write_group(&mut encoder, *group);
            }
            encoder.count(layout.vertices);
            copied &= cast_section(
                &left_memory,
                &mut left_source,
                &self.stored,
                &mut encoder,
                left.vertices_at,
                (left.vertices * VERTEX_BYTES) as u64,
                |mesh| bytemuck::cast_slice(mesh.vertices()),
            );
            copied &= cast_section(
                &right_memory,
                &mut right_source,
                &other.stored,
                &mut encoder,
                right.vertices_at,
                (right.vertices * VERTEX_BYTES) as u64,
                |mesh| bytemuck::cast_slice(mesh.vertices()),
            );
            encoder.count(layout.narrow);
            copied &= cast_section(
                &left_memory,
                &mut left_source,
                &self.stored,
                &mut encoder,
                left.narrow_at,
                (left.narrow * size_of::<u16>()) as u64,
                |mesh| bytemuck::cast_slice(mesh.narrow()),
            );
            copied &= cast_section(
                &right_memory,
                &mut right_source,
                &other.stored,
                &mut encoder,
                right.narrow_at,
                (right.narrow * size_of::<u16>()) as u64,
                |mesh| bytemuck::cast_slice(mesh.narrow()),
            );
            encoder.count(layout.wide);
            copied &= cast_section(
                &left_memory,
                &mut left_source,
                &self.stored,
                &mut encoder,
                left.wide_at,
                (left.wide * size_of::<u32>()) as u64,
                |mesh| bytemuck::cast_slice(mesh.wide()),
            );
            copied &= cast_section(
                &right_memory,
                &mut right_source,
                &other.stored,
                &mut encoder,
                right.wide_at,
                (right.wide * size_of::<u32>()) as u64,
                |mesh| bytemuck::cast_slice(mesh.wide()),
            );
            copied &= encoder.fault().is_none();
        }
        if !copied {
            return Err(Error::Corrupt);
        }
        streamed_mesh(
            writer,
            MeshProbe {
                objects: groups.len(),
                triangles: self.probe.triangles + other.probe.triangles,
                groups: Arc::from(groups),
            },
        )
    }
}

impl Clone for MeshGeometry {
    fn clone(&self) -> Self {
        Self {
            stored: self.stored.clone(),
            probe: self.probe.clone(),
        }
    }
}

impl std::fmt::Debug for MeshGeometry {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.stored.fmt(formatter)
    }
}

impl PartialEq for MeshGeometry {
    fn eq(&self, other: &Self) -> bool {
        self.stored == other.stored
    }
}

impl<T: Decode> Geometry<T> {
    pub fn resident(payload: T) -> Self {
        Self {
            stored: Stored::resident(payload),
        }
    }

    pub fn paged(store: &Arc<SpillStore>, payload: T) -> Result<Self, Error> {
        Ok(Self {
            stored: Stored::paged(store, payload)?,
        })
    }

    pub fn spilled(writer: SpilledWriter) -> Result<Self, Error> {
        let store = writer.store();
        let id = writer.finish::<T>()?;
        Ok(Self {
            stored: Stored::from_spill(&store, id),
        })
    }

    pub fn from_spill(store: &Arc<SpillStore>, id: StoreId<T>) -> Self {
        Self {
            stored: Stored::from_spill(store, id),
        }
    }

    pub fn load(&self) -> Result<Arc<T>, Error> {
        self.stored.load()
    }

    pub fn bytes(&self) -> Result<u64, Error> {
        self.stored.bytes()
    }

    pub fn write_blob(&self, writer: &mut Encoder<'_>) {
        write_blob(&self.stored, writer);
    }

    pub fn replace(&self, payload: T) -> Result<Self, Error> {
        Ok(Self {
            stored: self.stored.replace(payload)?,
        })
    }
}

impl<T> Clone for Geometry<T> {
    fn clone(&self) -> Self {
        Self {
            stored: self.stored.clone(),
        }
    }
}

impl<T: Decode + std::fmt::Debug> std::fmt::Debug for Geometry<T> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.stored.fmt(formatter)
    }
}

impl<T: Decode + PartialEq> PartialEq for Geometry<T> {
    fn eq(&self, other: &Self) -> bool {
        self.stored == other.stored
    }
}
