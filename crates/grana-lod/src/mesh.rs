use grana_geometry::{Digest, PackedMesh};
use meshoptimizer::Error;

use crate::clod::{clod_build, clod_default_config};
use crate::{ClodBounds, ClodGroup, ClodMesh};

const CLUSTER_TRIANGLES: usize = 128;
const CLUSTERED_TRIANGLES: usize = 512;
const VERTEX_FLOATS: usize = 6;
const NORMAL_WEIGHTS: [f32; 3] = [0.5, 0.5, 0.5];
const NORMAL_MASK: u32 = 0b111;

pub struct ClusterLod {
    objects: Vec<ObjectLod>,
}

pub struct LodSelection {
    mesh: PackedMesh,
    key: u64,
}

impl LodSelection {
    pub fn mesh(&self) -> &PackedMesh {
        &self.mesh
    }

    pub fn key(&self) -> u64 {
        self.key
    }

    pub(crate) fn into_mesh(self) -> PackedMesh {
        self.mesh
    }
}

enum ObjectLod {
    Base,
    Clustered {
        groups: Vec<ClodGroup>,
        clusters: Vec<Cluster>,
        indices: Vec<u32>,
    },
}

struct Cluster {
    group: u32,
    refined: i32,
    first_index: u32,
    index_count: u32,
}

pub fn worth(mesh: &PackedMesh) -> bool {
    mesh.groups()
        .iter()
        .any(|group| group.index_count() as usize / 3 >= CLUSTERED_TRIANGLES)
}

impl ClusterLod {
    pub fn build(mesh: &PackedMesh) -> Result<Self, Error> {
        let mut objects = Vec::with_capacity(mesh.object_count());
        for object in 0..mesh.object_count() {
            objects.push(build_object(mesh, object)?);
        }
        Ok(Self { objects })
    }

    pub fn clustered(&self) -> bool {
        self.objects
            .iter()
            .any(|object| matches!(object, ObjectLod::Clustered { .. }))
    }

    pub fn bytes(&self) -> u64 {
        self.objects
            .iter()
            .map(|object| match object {
                ObjectLod::Base => 0,
                ObjectLod::Clustered {
                    groups,
                    clusters,
                    indices,
                } => {
                    (groups.len() * size_of::<ClodGroup>()
                        + clusters.len() * size_of::<Cluster>()
                        + indices.len() * size_of::<u32>()) as u64
                }
            })
            .sum()
    }

    pub fn select(
        &self,
        source: &PackedMesh,
        target_pixels: f32,
        mut project: impl FnMut(ClodBounds) -> f32,
    ) -> LodSelection {
        assert!(
            target_pixels.is_finite() && target_pixels >= 0.0,
            "a cluster lod target is a finite pixel error"
        );
        assert_eq!(
            source.object_count(),
            self.objects.len(),
            "a cluster lod selects the mesh it was built from"
        );
        let mut objects = Vec::with_capacity(self.objects.len());
        let mut key = Digest::new();
        for (object, lod) in self.objects.iter().enumerate() {
            key.mix(object as u64);
            match lod {
                ObjectLod::Base => {
                    key.mix(u64::MAX);
                    objects.push(all_indices(source, object).collect::<Vec<_>>());
                }
                ObjectLod::Clustered {
                    groups,
                    clusters,
                    indices: stored,
                } => {
                    let errors = groups
                        .iter()
                        .map(|group| project(group.simplified))
                        .collect::<Vec<_>>();
                    let mut selected = Vec::new();
                    for cluster in clusters {
                        let over = errors[cluster.group as usize] > target_pixels;
                        let refined = cluster.refined < 0
                            || errors[cluster.refined as usize] <= target_pixels;
                        if over && refined {
                            key.mix(u64::from(cluster.first_index));
                            key.mix(u64::from(cluster.index_count));
                            let first = cluster.first_index as usize;
                            let end = first + cluster.index_count as usize;
                            selected.extend_from_slice(&stored[first..end]);
                        }
                    }
                    if selected.is_empty() {
                        key.mix(u64::MAX);
                        objects.push(all_indices(source, object).collect::<Vec<_>>());
                    } else {
                        objects.push(selected);
                    }
                }
            }
        }
        LodSelection {
            mesh: source.subset(&objects),
            key: key.finish(),
        }
    }
}

fn build_object(mesh: &PackedMesh, object: usize) -> Result<ObjectLod, Error> {
    let group = &mesh.groups()[object];
    let triangles = group.index_count() as usize / 3;
    if triangles < CLUSTERED_TRIANGLES {
        return Ok(ObjectLod::Base);
    }
    let vertex_count = group.vertex_count() as usize;
    let mut interleaved = vec![0.0; vertex_count * VERTEX_FLOATS];
    for vertex in 0..vertex_count {
        let position = mesh.position(object, vertex);
        let normal = mesh.normal(object, vertex);
        let at = vertex * VERTEX_FLOATS;
        interleaved[at..at + 3].copy_from_slice(&position);
        interleaved[at + 3..at + 6].copy_from_slice(&normal);
    }
    let indices = all_indices(mesh, object).collect::<Vec<_>>();
    let mut config = clod_default_config(CLUSTER_TRIANGLES)?;
    config.optimize_bounds = true;
    let input = ClodMesh {
        indices: &indices,
        index_count: indices.len(),
        vertex_count,
        vertex_positions: &interleaved,
        vertex_positions_stride: VERTEX_FLOATS * size_of::<f32>(),
        vertex_attributes: interleaved.get(3..),
        vertex_attributes_stride: VERTEX_FLOATS * size_of::<f32>(),
        attribute_weights: Some(&NORMAL_WEIGHTS),
        attribute_count: 3,
        attribute_protect_mask: NORMAL_MASK,
        ..ClodMesh::default()
    };
    let mut groups = Vec::new();
    let mut clusters = Vec::new();
    let mut stored = Vec::new();
    clod_build(config, input, |group, generated, _| {
        let id = groups.len() as i32;
        for cluster in generated {
            let first = stored.len() as u32;
            stored.extend_from_slice(cluster.indices);
            clusters.push(Cluster {
                group: id as u32,
                refined: cluster.refined,
                first_index: first,
                index_count: cluster.index_count as u32,
            });
        }
        groups.push(group);
        id
    })?;
    Ok(ObjectLod::Clustered {
        groups,
        clusters,
        indices: stored,
    })
}

fn all_indices(mesh: &PackedMesh, object: usize) -> impl Iterator<Item = u32> + '_ {
    let group = &mesh.groups()[object];
    let first = group.first_index() as usize;
    let end = first + group.index_count() as usize;
    let wide = group.wide();
    (first..end).map(move |at| {
        if wide {
            mesh.wide()[at]
        } else {
            u32::from(mesh.narrow()[at])
        }
    })
}
