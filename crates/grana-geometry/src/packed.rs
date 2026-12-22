use std::any::Any;
use std::io::{BufReader, Cursor, Read, Seek, SeekFrom, Write};
use std::sync::Arc;

use bytemuck::{Pod, Zeroable};
use glam::Vec3;

use grana_base::codec::{Decoder, Encoder, FAULT_TAG, FAULT_VALUE, Fault};

use crate::Mesh;
use crate::reframe::Reframe;
use grana_core::Stretch;
use grana_store::{Decode, Error, Payload};

pub(crate) const UNIT: f32 = 65535.0;
const NARROW_LIMIT: usize = u16::MAX as usize;

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Pod, Zeroable)]
pub struct PackedVertex {
    position: [u16; 3],
    normal: [u16; 2],
}

impl PackedVertex {
    pub fn new(position: [u16; 3], normal: [u16; 2]) -> Self {
        Self { position, normal }
    }

    pub fn position(self) -> [u16; 3] {
        self.position
    }

    pub fn normal(self) -> [u16; 2] {
        self.normal
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GeometryGroup {
    min: [f32; 3],
    scale: [f32; 3],
    first_vertex: u32,
    vertex_count: u32,
    first_index: u32,
    index_count: u32,
    wide: bool,
}

impl GeometryGroup {
    pub fn new(
        min: [f32; 3],
        scale: [f32; 3],
        first_vertex: u32,
        vertex_count: u32,
        first_index: u32,
        index_count: u32,
        wide: bool,
    ) -> Self {
        Self {
            min,
            scale,
            first_vertex,
            vertex_count,
            first_index,
            index_count,
            wide,
        }
    }

    pub fn min(self) -> [f32; 3] {
        self.min
    }

    pub fn scale(self) -> [f32; 3] {
        self.scale
    }

    pub fn first_vertex(self) -> u32 {
        self.first_vertex
    }

    pub fn vertex_count(self) -> u32 {
        self.vertex_count
    }

    pub fn first_index(self) -> u32 {
        self.first_index
    }

    pub fn index_count(self) -> u32 {
        self.index_count
    }

    pub fn wide(self) -> bool {
        self.wide
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct PackedMesh {
    groups: Vec<GeometryGroup>,
    vertices: Vec<PackedVertex>,
    narrow: Vec<u16>,
    wide: Vec<u32>,
}

impl PackedMesh {
    pub fn new(mesh: Mesh) -> Self {
        let vertices = mesh.vertices();
        let indices = mesh.indices();
        if indices.is_empty() {
            assert!(vertices.is_empty(), "an empty mesh carries no vertices");
            return Self::default();
        }
        let objects = vertices
            .iter()
            .map(|vertex| vertex.object() as usize)
            .max()
            .map_or(0, |object| object + 1);
        assert!(objects > 0, "a non empty mesh names an object");
        let mut counts = vec![0u32; objects];
        let mut low = vec![[f32::INFINITY; 3]; objects];
        let mut high = vec![[f32::NEG_INFINITY; 3]; objects];
        for vertex in vertices {
            let object = vertex.object() as usize;
            assert!(object < objects, "a mesh vertex names an object");
            counts[object] += 1;
            for (axis, value) in vertex.position().into_iter().enumerate() {
                low[object][axis] = low[object][axis].min(value);
                high[object][axis] = high[object][axis].max(value);
            }
        }
        assert!(
            counts.iter().all(|count| *count > 0),
            "every mesh object carries vertices"
        );
        let mut first = vec![0u32; objects];
        let mut next = 0u32;
        for (slot, count) in first.iter_mut().zip(&counts) {
            assert!((next as u64) + u64::from(*count) <= u64::from(u32::MAX));
            *slot = next;
            next += *count;
        }
        let mut scale = vec![[0.0f32; 3]; objects];
        for object in 0..objects {
            for axis in 0..3 {
                let extent = high[object][axis] - low[object][axis];
                scale[object][axis] = if extent > 0.0 { extent / UNIT } else { 0.0 };
            }
        }
        let mut local = vec![0u32; vertices.len()];
        let mut packed = vec![PackedVertex::new([0; 3], [0; 2]); vertices.len()];
        let mut cursor = first.clone();
        for (index, vertex) in vertices.iter().enumerate() {
            let object = vertex.object() as usize;
            let at = cursor[object] as usize;
            cursor[object] += 1;
            local[index] = at as u32;
            let position = [0, 1, 2].map(|axis| {
                quantize(
                    vertex.position()[axis],
                    low[object][axis],
                    scale[object][axis],
                )
            });
            packed[at] = PackedVertex::new(position, encode_normal(vertex.normal()));
        }
        let mut triangles = vec![0u32; objects];
        for triangle in indices.as_chunks::<3>().0 {
            let object = vertices[triangle[0] as usize].object() as usize;
            assert!(
                triangle
                    .iter()
                    .all(|index| vertices[*index as usize].object() as usize == object),
                "a mesh triangle belongs to one object"
            );
            triangles[object] += 1;
        }
        assert!(
            triangles.iter().all(|count| *count > 0),
            "every mesh object carries triangles"
        );
        let mut first_index = vec![0u32; objects];
        let mut next_narrow = 0u32;
        let mut next_wide = 0u32;
        for object in 0..objects {
            if counts[object] > NARROW_LIMIT as u32 {
                first_index[object] = next_wide;
                next_wide += triangles[object] * 3;
            } else {
                first_index[object] = next_narrow;
                next_narrow += triangles[object] * 3;
            }
        }
        let mut narrow = vec![0u16; next_narrow as usize];
        let mut wide = vec![0u32; next_wide as usize];
        let mut narrow_cursor = first_index.clone();
        let mut wide_cursor = first_index.clone();
        for triangle in indices.as_chunks::<3>().0 {
            let object = vertices[triangle[0] as usize].object() as usize;
            if counts[object] > NARROW_LIMIT as u32 {
                let start = wide_cursor[object] as usize;
                wide_cursor[object] += 3;
                for (offset, index) in triangle.iter().enumerate() {
                    wide[start + offset] = local[*index as usize] - first[object];
                }
            } else {
                let start = narrow_cursor[object] as usize;
                narrow_cursor[object] += 3;
                for (offset, index) in triangle.iter().enumerate() {
                    narrow[start + offset] = (local[*index as usize] - first[object]) as u16;
                }
            }
        }
        let groups = (0..objects)
            .map(|object| {
                GeometryGroup::new(
                    low[object],
                    scale[object],
                    first[object],
                    counts[object],
                    first_index[object],
                    triangles[object] * 3,
                    counts[object] > NARROW_LIMIT as u32,
                )
            })
            .collect();
        Self {
            groups,
            vertices: packed,
            narrow,
            wide,
        }
    }

    pub fn from_parts(
        groups: Vec<GeometryGroup>,
        vertices: Vec<PackedVertex>,
        narrow: Vec<u16>,
        wide: Vec<u32>,
    ) -> Option<Self> {
        let mut next_vertex = 0usize;
        let mut next_narrow = 0usize;
        let mut next_wide = 0usize;
        for group in &groups {
            if group.vertex_count == 0
                || group.index_count == 0
                || !group.index_count.is_multiple_of(3)
            {
                return None;
            }
            if group.first_vertex as usize != next_vertex {
                return None;
            }
            next_vertex = next_vertex.checked_add(group.vertex_count as usize)?;
            if next_vertex > vertices.len() {
                return None;
            }
            if group
                .min
                .iter()
                .chain(&group.scale)
                .any(|value| !value.is_finite())
                || group.scale.iter().any(|value| *value < 0.0)
                || (0..3).any(|axis| !(group.min[axis] + UNIT * group.scale[axis]).is_finite())
            {
                return None;
            }
            if group.wide {
                if group.first_index as usize != next_wide {
                    return None;
                }
                let end = next_wide.checked_add(group.index_count as usize)?;
                if end > wide.len()
                    || wide[next_wide..end]
                        .iter()
                        .any(|index| *index >= group.vertex_count)
                {
                    return None;
                }
                next_wide = end;
            } else {
                if group.vertex_count > u32::from(u16::MAX) {
                    return None;
                }
                if group.first_index as usize != next_narrow {
                    return None;
                }
                let end = next_narrow.checked_add(group.index_count as usize)?;
                if end > narrow.len()
                    || narrow[next_narrow..end]
                        .iter()
                        .any(|index| u32::from(*index) >= group.vertex_count)
                {
                    return None;
                }
                next_narrow = end;
            }
        }
        if next_vertex != vertices.len() || next_narrow != narrow.len() || next_wide != wide.len() {
            return None;
        }
        Some(Self {
            groups,
            vertices,
            narrow,
            wide,
        })
    }

    pub fn to_bytes(&self) -> Vec<u8> {
        let mut bytes = Vec::with_capacity(self.byte_length());
        let mut writer = Encoder::memory(&mut bytes);
        self.write(&mut writer);
        drop(writer);
        assert_eq!(
            bytes.len(),
            self.byte_length(),
            "a packed mesh encodes its own size"
        );
        bytes
    }

    fn write(&self, writer: &mut Encoder<'_>) {
        writer.count(self.groups.len());
        for group in &self.groups {
            for value in group.min.iter().chain(&group.scale) {
                writer.f32(*value);
            }
            writer.u32(group.first_vertex);
            writer.u32(group.vertex_count);
            writer.u32(group.first_index);
            writer.u32(group.index_count);
            writer.u8(u8::from(group.wide));
        }
        writer.count(self.vertices.len());
        writer.raw(bytemuck::cast_slice(&self.vertices));
        writer.count(self.narrow.len());
        writer.raw(bytemuck::cast_slice(&self.narrow));
        writer.count(self.wide.len());
        writer.raw(bytemuck::cast_slice(&self.wide));
    }

    pub fn from_bytes(bytes: &[u8]) -> Option<Self> {
        Self::decode(bytes).ok()
    }

    fn decode(bytes: &[u8]) -> Result<Self, Fault> {
        let mut reader = Decoder::memory(bytes);
        Self::decode_stream(&mut reader)
    }

    fn decode_stream(reader: &mut Decoder<'_>) -> Result<Self, Fault> {
        let groups = reader.count(6 * size_of::<f32>() + 4 * size_of::<u32>() + 1)?;
        let mut decoded = Vec::with_capacity(groups);
        for _ in 0..groups {
            let mut values = [0.0f32; 6];
            for value in &mut values {
                *value = reader.f32()?;
            }
            let first_vertex = reader.u32()?;
            let vertex_count = reader.u32()?;
            let first_index = reader.u32()?;
            let index_count = reader.u32()?;
            let wide = match reader.u8()? {
                0 => false,
                1 => true,
                _ => return Err(FAULT_TAG),
            };
            decoded.push(GeometryGroup::new(
                [values[0], values[1], values[2]],
                [values[3], values[4], values[5]],
                first_vertex,
                vertex_count,
                first_index,
                index_count,
                wide,
            ));
        }
        let vertices = reader.count(5 * size_of::<u16>())?;
        let mut packed = Vec::with_capacity(vertices);
        for _ in 0..vertices {
            packed.push(PackedVertex::new(
                [reader.u16()?, reader.u16()?, reader.u16()?],
                [reader.u16()?, reader.u16()?],
            ));
        }
        let narrow = reader.count(size_of::<u16>())?;
        let mut narrow_indices = Vec::with_capacity(narrow);
        for _ in 0..narrow {
            narrow_indices.push(reader.u16()?);
        }
        let wide = reader.count(size_of::<u32>())?;
        let mut wide_indices = Vec::with_capacity(wide);
        for _ in 0..wide {
            wide_indices.push(reader.u32()?);
        }
        reader.done()?;
        Self::from_parts(decoded, packed, narrow_indices, wide_indices).ok_or(FAULT_VALUE)
    }

    pub fn byte_length(&self) -> usize {
        4 * size_of::<u32>()
            + self.groups.len() * (6 * size_of::<f32>() + 4 * size_of::<u32>() + size_of::<u8>())
            + self.vertices.len() * 5 * size_of::<u16>()
            + self.narrow.len() * size_of::<u16>()
            + self.wide.len() * size_of::<u32>()
    }

    pub fn groups(&self) -> &[GeometryGroup] {
        &self.groups
    }

    pub fn vertices(&self) -> &[PackedVertex] {
        &self.vertices
    }

    pub fn narrow(&self) -> &[u16] {
        &self.narrow
    }

    pub fn wide(&self) -> &[u32] {
        &self.wide
    }

    pub fn object_count(&self) -> usize {
        self.groups.len()
    }

    pub fn subset(&self, indices: &[Vec<u32>]) -> Self {
        assert_eq!(
            indices.len(),
            self.groups.len(),
            "a packed mesh subset names every object"
        );
        let mut objects = Vec::with_capacity(indices.len());
        for (object, selected) in indices.iter().enumerate() {
            let group = &self.groups[object];
            assert!(
                !selected.is_empty() && selected.len().is_multiple_of(3),
                "a packed mesh subset holds whole triangles"
            );
            let mut remap = vec![u32::MAX; group.vertex_count as usize];
            let mut vertices = Vec::new();
            let mut local = Vec::with_capacity(selected.len());
            for source in selected {
                let source = *source as usize;
                assert!(
                    source < group.vertex_count as usize,
                    "a packed mesh subset vertex lies inside its object"
                );
                let mapped = if remap[source] == u32::MAX {
                    let mapped = vertices.len() as u32;
                    remap[source] = mapped;
                    vertices.push(self.vertices[group.first_vertex as usize + source]);
                    mapped
                } else {
                    remap[source]
                };
                local.push(mapped);
            }
            objects.push((vertices, local));
        }
        let mut groups = Vec::with_capacity(objects.len());
        let mut vertices = Vec::new();
        let mut narrow = Vec::new();
        let mut wide = Vec::new();
        for (object, (object_vertices, object_indices)) in objects.into_iter().enumerate() {
            let first_vertex =
                u32::try_from(vertices.len()).expect("a packed mesh subset fits u32 vertices");
            let vertex_count =
                u32::try_from(object_vertices.len()).expect("a packed object fits u32 vertices");
            let index_count =
                u32::try_from(object_indices.len()).expect("a packed object fits u32 indices");
            let use_wide = vertex_count > NARROW_LIMIT as u32;
            let first_index = if use_wide {
                u32::try_from(wide.len()).expect("a packed mesh subset fits u32 indices")
            } else {
                u32::try_from(narrow.len()).expect("a packed mesh subset fits u32 indices")
            };
            if use_wide {
                wide.extend_from_slice(&object_indices);
            } else {
                narrow.extend(
                    object_indices
                        .iter()
                        .map(|index| u16::try_from(*index).expect("a narrow index fits u16")),
                );
            }
            let group = &self.groups[object];
            groups.push(GeometryGroup::new(
                group.min,
                group.scale,
                first_vertex,
                vertex_count,
                first_index,
                index_count,
                use_wide,
            ));
            vertices.extend_from_slice(&object_vertices);
        }
        Self {
            groups,
            vertices,
            narrow,
            wide,
        }
    }

    pub fn merge(&self, other: &Self) -> Result<Self, Error> {
        if other.groups.is_empty() {
            return Ok(self.clone());
        }
        if self.groups.is_empty() {
            return Ok(other.clone());
        }
        let base_vertex = u32::try_from(self.vertices.len()).map_err(|_| Error::Corrupt)?;
        let base_narrow = u32::try_from(self.narrow.len()).map_err(|_| Error::Corrupt)?;
        let base_wide = u32::try_from(self.wide.len()).map_err(|_| Error::Corrupt)?;
        let mut groups = Vec::with_capacity(self.groups.len() + other.groups.len());
        groups.extend_from_slice(&self.groups);
        for group in &other.groups {
            groups.push(GeometryGroup::new(
                group.min,
                group.scale,
                group
                    .first_vertex
                    .checked_add(base_vertex)
                    .ok_or(Error::Corrupt)?,
                group.vertex_count,
                group
                    .first_index
                    .checked_add(if group.wide { base_wide } else { base_narrow })
                    .ok_or(Error::Corrupt)?,
                group.index_count,
                group.wide,
            ));
        }
        let mut vertices = self.vertices.clone();
        vertices.extend_from_slice(&other.vertices);
        let mut narrow = self.narrow.clone();
        narrow.extend_from_slice(&other.narrow);
        let mut wide = self.wide.clone();
        wide.extend_from_slice(&other.wide);
        Ok(Self {
            groups,
            vertices,
            narrow,
            wide,
        })
    }

    pub fn edited(&self, edits: &[(usize, Option<&Self>)]) -> Self {
        assert!(
            edits.iter().all(|(object, _)| *object < self.groups.len()),
            "an edited packed mesh names its own objects"
        );
        let mut table: Vec<Option<Option<&Self>>> = vec![None; self.groups.len()];
        for (object, mesh) in edits {
            if table[*object].is_none() {
                table[*object] = Some(*mesh);
            }
        }
        let mut kept = 0usize;
        let mut vertex_total = 0usize;
        let mut narrow_total = 0usize;
        let mut wide_total = 0usize;
        for (object, group) in self.groups.iter().enumerate() {
            let group = match table[object] {
                Some(None) => continue,
                Some(Some(replacement)) => {
                    assert!(
                        replacement.groups.len() == 1,
                        "an edited object is replaced by one packed object"
                    );
                    &replacement.groups[0]
                }
                None => group,
            };
            kept += 1;
            vertex_total += group.vertex_count as usize;
            if group.wide {
                wide_total += group.index_count as usize;
            } else {
                narrow_total += group.index_count as usize;
            }
        }
        let mut groups = Vec::with_capacity(kept);
        let mut vertices = Vec::with_capacity(vertex_total);
        let mut narrow = Vec::with_capacity(narrow_total);
        let mut wide = Vec::with_capacity(wide_total);
        for (object, group) in self.groups.iter().enumerate() {
            let (source, group) = match table[object] {
                Some(None) => continue,
                Some(Some(replacement)) => (replacement, &replacement.groups[0]),
                None => (self, group),
            };
            source.push_group(*group, &mut groups, &mut vertices, &mut narrow, &mut wide);
        }
        Self {
            groups,
            vertices,
            narrow,
            wide,
        }
    }

    fn push_group(
        &self,
        group: GeometryGroup,
        groups: &mut Vec<GeometryGroup>,
        vertices: &mut Vec<PackedVertex>,
        narrow: &mut Vec<u16>,
        wide: &mut Vec<u32>,
    ) {
        let first_vertex = vertices.len() as u32;
        let start = group.first_vertex as usize;
        vertices.extend_from_slice(&self.vertices[start..start + group.vertex_count as usize]);
        let first_index = if group.wide {
            let first = wide.len() as u32;
            let start = group.first_index as usize;
            wide.extend_from_slice(&self.wide[start..start + group.index_count as usize]);
            first
        } else {
            let first = narrow.len() as u32;
            let start = group.first_index as usize;
            narrow.extend_from_slice(&self.narrow[start..start + group.index_count as usize]);
            first
        };
        groups.push(GeometryGroup::new(
            group.min,
            group.scale,
            first_vertex,
            group.vertex_count,
            first_index,
            group.index_count,
            group.wide,
        ));
    }

    pub fn without(&self, object: usize) -> Self {
        assert!(
            object < self.groups.len(),
            "the removed object names a packed object"
        );
        self.edited(&[(object, None)])
    }

    pub fn scaled(&self, stretch: Stretch) -> Self {
        let factor = stretch.axes();
        let gradient = stretch.gradient();
        Self {
            groups: self
                .groups
                .iter()
                .map(|group| {
                    GeometryGroup::new(
                        [0, 1, 2].map(|axis| group.min[axis] * factor[axis]),
                        [0, 1, 2].map(|axis| group.scale[axis] * factor[axis]),
                        group.first_vertex,
                        group.vertex_count,
                        group.first_index,
                        group.index_count,
                        group.wide,
                    )
                })
                .collect(),
            vertices: self
                .vertices
                .iter()
                .map(|vertex| {
                    let normal = gradient * Vec3::from(decode_normal(vertex.normal));
                    PackedVertex::new(vertex.position, encode_normal(normal.to_array()))
                })
                .collect(),
            narrow: self.narrow.clone(),
            wide: self.wide.clone(),
        }
    }

    pub fn rebased(&self, reframe: &Reframe<'_>) -> Self {
        if let Some(delta) = reframe.shift() {
            return Self {
                groups: self
                    .groups
                    .iter()
                    .map(|group| {
                        GeometryGroup::new(
                            [0, 1, 2].map(|axis| group.min[axis] + delta[axis]),
                            group.scale,
                            group.first_vertex,
                            group.vertex_count,
                            group.first_index,
                            group.index_count,
                            group.wide,
                        )
                    })
                    .collect(),
                vertices: self.vertices.clone(),
                narrow: self.narrow.clone(),
                wide: self.wide.clone(),
            };
        }
        let mut vertices = Vec::with_capacity(self.vertices.len());
        let mut groups = Vec::with_capacity(self.groups.len());
        for (object, group) in self.groups.iter().enumerate() {
            let probe =
                crate::reframe::normal_probe([0, 1, 2].map(|axis| group.scale[axis] * UNIT));
            let mut moved = Vec::with_capacity(group.vertex_count as usize);
            for vertex in 0..group.vertex_count as usize {
                let point = self.position(object, vertex);
                let normal = self.normal(object, vertex);
                moved.push((reframe.point(point), reframe.normal(point, normal, probe)));
            }
            let mut min = [f32::INFINITY; 3];
            let mut max = [f32::NEG_INFINITY; 3];
            for (point, _) in &moved {
                assert!(
                    point.iter().all(|value| value.is_finite()),
                    "a rebased mesh stays at finite positions"
                );
                for axis in 0..3 {
                    min[axis] = min[axis].min(point[axis]);
                    max[axis] = max[axis].max(point[axis]);
                }
            }
            let extent = [0, 1, 2].map(|axis| max[axis] - min[axis]);
            let scale = [0, 1, 2].map(|axis| match extent[axis] > 0.0 {
                true => extent[axis] / UNIT,
                false => 0.0,
            });
            for (point, normal) in moved {
                vertices.push(PackedVertex::new(
                    [0, 1, 2].map(|axis| quantize(point[axis], min[axis], scale[axis])),
                    encode_normal(normal),
                ));
            }
            groups.push(GeometryGroup::new(
                min,
                scale,
                group.first_vertex,
                group.vertex_count,
                group.first_index,
                group.index_count,
                group.wide,
            ));
        }
        Self {
            groups,
            vertices,
            narrow: self.narrow.clone(),
            wide: self.wide.clone(),
        }
    }

    pub fn retain(&self, keep: &[bool]) -> Self {
        assert_eq!(
            keep.len(),
            self.groups.len(),
            "the kept objects cover every packed object"
        );
        let edits = keep
            .iter()
            .enumerate()
            .filter(|(_, kept)| !**kept)
            .map(|(object, _)| (object, None))
            .collect::<Vec<_>>();
        self.edited(&edits)
    }

    pub fn vertex_count(&self) -> usize {
        self.vertices.len()
    }

    pub fn triangle_count(&self) -> usize {
        self.groups
            .iter()
            .map(|group| group.index_count as usize / 3)
            .sum()
    }

    pub fn is_empty(&self) -> bool {
        self.groups.is_empty()
    }

    pub fn bytes(&self) -> u64 {
        (self.groups.len() * size_of::<GeometryGroup>()
            + self.vertices.len() * size_of::<PackedVertex>()
            + self.narrow.len() * size_of::<u16>()
            + self.wide.len() * size_of::<u32>()) as u64
    }

    pub fn triangle(&self, object: usize, triangle: usize) -> [[f32; 3]; 3] {
        let group = self.packed_group(object, triangle);
        let start = group.first_index as usize + triangle * 3;
        [0, 1, 2].map(|corner| {
            let index = self.corner(group, start + corner);
            self.dequantize(group, index)
        })
    }

    pub fn triangle_vertices(&self, object: usize, triangle: usize) -> [u32; 3] {
        let group = self.packed_group(object, triangle);
        let start = group.first_index as usize + triangle * 3;
        [0, 1, 2].map(|corner| self.corner(group, start + corner))
    }

    fn packed_group(&self, object: usize, triangle: usize) -> &GeometryGroup {
        let group = self
            .groups
            .get(object)
            .expect("the triangle names a packed object");
        assert!(
            triangle < group.index_count as usize / 3,
            "the triangle lies inside its packed object"
        );
        group
    }

    fn corner(&self, group: &GeometryGroup, index: usize) -> u32 {
        if group.wide {
            self.wide[index]
        } else {
            u32::from(self.narrow[index])
        }
    }

    fn dequantize(&self, group: &GeometryGroup, vertex: u32) -> [f32; 3] {
        let packed = self.vertices[group.first_vertex as usize + vertex as usize];
        [0, 1, 2].map(|axis| group.min[axis] + f32::from(packed.position[axis]) * group.scale[axis])
    }

    pub fn position(&self, object: usize, vertex: usize) -> [f32; 3] {
        let group = self
            .groups
            .get(object)
            .expect("the vertex names a packed object");
        assert!(
            vertex < group.vertex_count as usize,
            "the vertex lies inside its packed object"
        );
        self.dequantize(group, vertex as u32)
    }

    pub fn normal(&self, object: usize, vertex: usize) -> [f32; 3] {
        let group = self
            .groups
            .get(object)
            .expect("the normal names a packed object");
        assert!(
            vertex < group.vertex_count as usize,
            "the normal lies inside its packed object"
        );
        let packed = self.vertices[group.first_vertex as usize + vertex].normal;
        decode_normal(packed)
    }
}

pub(crate) fn decode_normal(packed: [u16; 2]) -> [f32; 3] {
    let [mut x, mut y] = packed.map(|value| f32::from(value) / UNIT * 2.0 - 1.0);
    let z = 1.0 - x.abs() - y.abs();
    if z < 0.0 {
        let across = (1.0 - y.abs()) * sign(x);
        let down = (1.0 - x.abs()) * sign(y);
        x = across;
        y = down;
    }
    let normal = Vec3::new(x, y, z).normalize_or_zero();
    if normal == Vec3::ZERO {
        [0.0, 0.0, 1.0]
    } else {
        normal.to_array()
    }
}

pub(crate) fn quantize(value: f32, min: f32, scale: f32) -> u16 {
    if scale <= 0.0 {
        return 0;
    }
    ((value - min) / scale).round().clamp(0.0, UNIT) as u16
}

pub(crate) fn encode_normal(normal: [f32; 3]) -> [u16; 2] {
    let normal = Vec3::from(normal).normalize_or_zero();
    let normal = if normal == Vec3::ZERO {
        Vec3::Z
    } else {
        normal
    };
    let sum = normal.x.abs() + normal.y.abs() + normal.z.abs();
    let mut x = normal.x / sum;
    let mut y = normal.y / sum;
    if normal.z < 0.0 {
        let across = (1.0 - y.abs()) * sign(x);
        let down = (1.0 - x.abs()) * sign(y);
        x = across;
        y = down;
    }
    [quantize_unit(x), quantize_unit(y)]
}

fn quantize_unit(value: f32) -> u16 {
    (((value * 0.5 + 0.5).clamp(0.0, 1.0)) * UNIT).round() as u16
}

fn sign(value: f32) -> f32 {
    if value < 0.0 { -1.0 } else { 1.0 }
}

impl Payload for PackedMesh {
    fn encode(&self) -> Vec<u8> {
        self.to_bytes()
    }

    fn encode_to(&self, sink: &mut dyn Write) -> std::io::Result<()> {
        let mut writer = Encoder::writer(sink);
        self.write(&mut writer);
        match writer.fault() {
            None => Ok(()),
            Some(fault) => Err(std::io::Error::new(
                std::io::ErrorKind::WriteZero,
                fault.to_string(),
            )),
        }
    }

    fn stored_bytes(&self) -> u64 {
        PackedMesh::byte_length(self) as u64
    }

    fn into_any(self: Arc<Self>) -> Arc<dyn Any + Send + Sync> {
        self
    }
}

impl Decode for PackedMesh {
    fn decode(bytes: &[u8]) -> Option<Self> {
        Self::from_bytes(bytes)
    }

    fn decode_reader<S: Read>(source: &mut S, length: usize) -> Option<Self> {
        let mut reader = Decoder::reader(source, length);
        Self::decode_stream(&mut reader).ok()
    }

    fn validate<S: Read + Seek>(source: &mut S) -> bool {
        PackedMesh::probe_reader(source).is_some()
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct MeshProbe {
    pub objects: usize,
    pub triangles: usize,
    pub groups: Arc<[GeometryGroup]>,
}

impl MeshProbe {
    pub fn of(mesh: &PackedMesh) -> Self {
        Self {
            objects: mesh.object_count(),
            triangles: mesh.triangle_count(),
            groups: Arc::from(mesh.groups()),
        }
    }

    pub fn group(&self, object: usize) -> GeometryGroup {
        self.groups[object]
    }

    pub fn triangles_of(&self, object: usize) -> usize {
        self.groups[object].index_count() as usize / 3
    }
}

impl PackedMesh {
    pub fn probe(bytes: &[u8]) -> Option<MeshProbe> {
        Self::probe_reader(&mut Cursor::new(bytes))
    }

    pub fn probe_reader<S: Read + Seek>(source: &mut S) -> Option<MeshProbe> {
        let total = source.seek(SeekFrom::End(0)).ok()? as usize;
        source.seek(SeekFrom::Start(0)).ok()?;
        mesh_bytes_sound(source, total)
    }
}

fn mesh_bytes_sound<S: Read + Seek>(source: &mut S, total: usize) -> Option<MeshProbe> {
    struct Cursor<'a, S: Read + Seek> {
        reader: BufReader<&'a mut S>,
        at: usize,
        total: usize,
    }
    impl<S: Read + Seek> Cursor<'_, S> {
        fn u8(&mut self) -> Option<u8> {
            let mut byte = [0u8; 1];
            self.reader.read_exact(&mut byte).ok()?;
            self.at += 1;
            Some(byte[0])
        }

        fn u32(&mut self) -> Option<u32> {
            let mut bytes = [0u8; 4];
            self.reader.read_exact(&mut bytes).ok()?;
            self.at += 4;
            Some(u32::from_le_bytes(bytes))
        }

        fn f32(&mut self) -> Option<f32> {
            let mut bytes = [0u8; 4];
            self.reader.read_exact(&mut bytes).ok()?;
            self.at += 4;
            Some(f32::from_le_bytes(bytes))
        }

        fn remaining(&self) -> usize {
            self.total - self.at
        }

        fn seek_to(&mut self, at: usize) -> Option<()> {
            self.reader.seek(SeekFrom::Start(at as u64)).ok()?;
            self.at = at;
            Some(())
        }

        fn section(&mut self, stride: usize) -> Option<(usize, usize)> {
            let count = self.u32()? as usize;
            let length = count.checked_mul(stride)?;
            if length > self.remaining() {
                return None;
            }
            let start = self.at;
            self.reader.seek(SeekFrom::Current(length as i64)).ok()?;
            self.at += length;
            Some((count, start))
        }
    }
    let mut reader = Cursor {
        reader: BufReader::with_capacity(1 << 16, source),
        at: 0,
        total,
    };
    let (groups, groups_start) = reader.section(41)?;
    struct Held {
        min: [f32; 3],
        scale: [f32; 3],
        first_vertex: u32,
        vertex_count: u32,
        first_index: u32,
        index_count: u32,
        wide: bool,
    }
    let mut held = Vec::with_capacity(groups);
    reader.seek_to(groups_start)?;
    for _ in 0..groups {
        let mut min = [0.0f32; 3];
        let mut scale = [0.0f32; 3];
        for value in min.iter_mut().chain(scale.iter_mut()) {
            *value = reader.f32()?;
        }
        let first_vertex = reader.u32()?;
        let vertex_count = reader.u32()?;
        let first_index = reader.u32()?;
        let index_count = reader.u32()?;
        let wide = match reader.u8()? {
            0 => false,
            1 => true,
            _ => return None,
        };
        if vertex_count == 0
            || index_count == 0
            || !index_count.is_multiple_of(3)
            || min
                .iter()
                .chain(scale.iter())
                .any(|value| !value.is_finite())
            || scale.iter().any(|value| *value < 0.0)
            || (0..3).any(|axis| !(min[axis] + UNIT * scale[axis]).is_finite())
        {
            return None;
        }
        held.push(Held {
            min,
            scale,
            first_vertex,
            vertex_count,
            first_index,
            index_count,
            wide,
        });
    }
    let (vertices, _) = reader.section(5 * size_of::<u16>())?;
    let (narrow_len, narrow_start) = reader.section(size_of::<u16>())?;
    let (wide_len, wide_start) = reader.section(size_of::<u32>())?;
    if reader.at != total {
        return None;
    }
    let mut next_vertex = 0usize;
    let mut next_narrow = 0usize;
    let mut next_wide = 0usize;
    for group in &held {
        if group.first_vertex as usize != next_vertex {
            return None;
        }
        let vertex_end = next_vertex.checked_add(group.vertex_count as usize)?;
        if vertex_end > vertices {
            return None;
        }
        if group.wide {
            if group.first_index as usize != next_wide {
                return None;
            }
            let end = next_wide.checked_add(group.index_count as usize)?;
            if end > wide_len {
                return None;
            }
            reader.seek_to(wide_start + next_wide * size_of::<u32>())?;
            for _ in next_wide..end {
                if reader.u32()? >= group.vertex_count {
                    return None;
                }
            }
            next_wide = end;
        } else {
            if group.vertex_count > u32::from(u16::MAX) {
                return None;
            }
            if group.first_index as usize != next_narrow {
                return None;
            }
            let end = next_narrow.checked_add(group.index_count as usize)?;
            if end > narrow_len {
                return None;
            }
            reader.seek_to(narrow_start + next_narrow * size_of::<u16>())?;
            for _ in next_narrow..end {
                let mut bytes = [0u8; 2];
                reader.reader.read_exact(&mut bytes).ok()?;
                reader.at += 2;
                if u32::from(u16::from_le_bytes(bytes)) >= group.vertex_count {
                    return None;
                }
            }
            next_narrow = end;
        }
        next_vertex = vertex_end;
    }
    if next_vertex != vertices || next_narrow != narrow_len || next_wide != wide_len {
        return None;
    }
    let triangles = held
        .iter()
        .map(|group| group.index_count as usize / 3)
        .sum();
    let groups: Arc<[GeometryGroup]> = held
        .iter()
        .map(|group| {
            GeometryGroup::new(
                group.min,
                group.scale,
                group.first_vertex,
                group.vertex_count,
                group.first_index,
                group.index_count,
                group.wide,
            )
        })
        .collect::<Vec<_>>()
        .into();
    Some(MeshProbe {
        objects: held.len(),
        triangles,
        groups,
    })
}
