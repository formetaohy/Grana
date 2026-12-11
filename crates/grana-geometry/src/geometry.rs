use std::io::Read;
use std::sync::Arc;

use grana_codec::Encoder;
use grana_store::{Decode, Error, Page, SpillStore, SpilledWriter, StoreId, Stored};

use crate::packed::{MeshProbe, PackedMesh};

pub fn write_blob<T: Decode>(stored: &Stored<T>, writer: &mut Encoder<'_>) {
    match stored {
        Stored::Resident(payload) => match usize::try_from(payload.stored_bytes()) {
            Ok(length) => {
                writer.blob_from_writer(length, &mut |sink| payload.encode_to(sink));
            }
            Err(_) => writer.fail("the resident geometry fits in memory"),
        },
        Stored::Paged(page) => match page.source() {
            Ok(Some((length, mut source))) => writer.blob_from(length as usize, &mut source),
            Ok(None) => writer.fail("the paged geometry keeps its bytes"),
            Err(error) => writer.fail(&error.to_string()),
        },
    }
}

const GROUP_BYTES: usize = 6 * size_of::<f32>() + 4 * size_of::<u32>() + size_of::<u8>();
const VERTEX_BYTES: usize = 5 * size_of::<u16>();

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
            // The source streams groups, vertices, narrow, then wide; skip
            // each dropped span and the count words between sections.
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

    pub fn merge(&self, other: &Self) -> Result<Self, Error> {
        let mesh = self.load()?;
        let absorbed = other.load()?;
        self.replace(mesh.merge(&absorbed))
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
