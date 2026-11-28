use std::sync::Arc;

use grana_geometry::PackedMesh;
use grana_lod::{LodMesh, LodView, SharedLod};

#[derive(Clone)]
pub struct Surface {
    channel: usize,
    mesh: Arc<PackedMesh>,
    colors: Arc<Vec<[f32; 3]>>,
    lod: Arc<SharedLod>,
    revision: u64,
}

impl Surface {
    pub fn new(
        channel: usize,
        mesh: Arc<PackedMesh>,
        colors: Arc<Vec<[f32; 3]>>,
        lod: Arc<SharedLod>,
        revision: u64,
    ) -> Self {
        assert_eq!(
            colors.len(),
            mesh.object_count(),
            "a channel surface names one colour per traced label"
        );
        Self {
            channel,
            mesh,
            colors,
            lod,
            revision,
        }
    }

    pub fn view(&self) -> ChannelSurface<'_> {
        ChannelSurface::new(self.channel, &self.mesh, &self.colors, self.revision)
            .with_lod(&self.lod)
    }

    pub fn channel(&self) -> usize {
        self.channel
    }

    pub fn mesh(&self) -> &Arc<PackedMesh> {
        &self.mesh
    }

    pub fn colors(&self) -> &[[f32; 3]] {
        &self.colors
    }

    pub fn revision(&self) -> u64 {
        self.revision
    }
}

pub struct ChannelSurface<'a> {
    channel: usize,
    mesh: &'a Arc<PackedMesh>,
    colors: &'a [[f32; 3]],
    lod: Option<&'a Arc<SharedLod>>,
    revision: u64,
}

impl<'a> ChannelSurface<'a> {
    pub fn new(
        channel: usize,
        mesh: &'a Arc<PackedMesh>,
        colors: &'a [[f32; 3]],
        revision: u64,
    ) -> Self {
        assert_eq!(
            colors.len(),
            mesh.object_count(),
            "a channel surface names one colour per traced label"
        );
        Self {
            channel,
            mesh,
            colors,
            lod: None,
            revision,
        }
    }

    pub fn with_lod(mut self, lod: &'a Arc<SharedLod>) -> Self {
        self.lod = Some(lod);
        self
    }

    pub fn channel(&self) -> usize {
        self.channel
    }

    pub fn mesh(&self) -> &Arc<PackedMesh> {
        self.mesh
    }

    pub fn mesh_at(&self, view: Option<LodView>) -> LodMesh {
        match (self.lod, view) {
            (Some(lod), Some(view)) => lod.mesh(self.mesh, view),
            _ => LodMesh::base(Arc::clone(self.mesh)),
        }
    }

    pub fn colors(&self) -> &[[f32; 3]] {
        self.colors
    }

    pub fn revision(&self) -> u64 {
        self.revision
    }

    pub fn lod_revision(&self) -> u64 {
        self.lod.map_or(0, |lod| lod.revision())
    }
}
