use std::sync::Arc;

use grana_store::{Decode, Error, SpillStore, Stored};

use crate::packed::{MeshProbe, PackedMesh};

pub struct Geometry<T> {
    stored: Stored<T>,
}

pub struct MeshGeometry {
    stored: Stored<PackedMesh>,
    probe: MeshProbe,
}

impl MeshGeometry {
    pub fn resident(payload: PackedMesh) -> Self {
        let probe = MeshProbe {
            objects: payload.object_count(),
            triangles: payload.triangle_count(),
        };
        Self {
            stored: Stored::resident(payload),
            probe,
        }
    }

    pub fn paged(store: &Arc<SpillStore>, payload: PackedMesh) -> Result<Self, Error> {
        let probe = MeshProbe {
            objects: payload.object_count(),
            triangles: payload.triangle_count(),
        };
        Ok(Self {
            stored: Stored::paged(store, payload)?,
            probe,
        })
    }

    pub fn encoded(store: &Arc<SpillStore>, bytes: Vec<u8>) -> Result<Self, Error> {
        let probe = PackedMesh::probe(&bytes).ok_or(Error::Corrupt)?;
        Ok(Self {
            stored: Stored::encoded(store, bytes)?,
            probe,
        })
    }

    pub fn probe(&self) -> MeshProbe {
        self.probe
    }

    pub fn load(&self) -> Result<Arc<PackedMesh>, Error> {
        self.stored.load()
    }

    pub fn bytes(&self) -> u64 {
        self.stored.bytes()
    }

    pub fn copy(&self) -> Option<Vec<u8>> {
        self.stored.copy()
    }

    pub fn replace(&self, payload: PackedMesh) -> Result<Self, Error> {
        let probe = MeshProbe {
            objects: payload.object_count(),
            triangles: payload.triangle_count(),
        };
        Ok(Self {
            stored: self.stored.replace(payload)?,
            probe,
        })
    }

    pub fn without(&self, object: usize) -> Result<Option<Self>, Error> {
        let mesh = self.load()?;
        if object >= mesh.object_count() {
            return Ok(None);
        }
        self.replace(mesh.without(object)).map(Some)
    }

    pub fn retain(&self, keep: &[bool]) -> Result<Self, Error> {
        let mesh = self.load()?;
        assert_eq!(
            keep.len(),
            mesh.object_count(),
            "the kept objects cover every packed object"
        );
        self.replace(mesh.retain(keep))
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
            probe: self.probe,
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

    pub fn encoded(store: &Arc<SpillStore>, bytes: Vec<u8>) -> Result<Self, Error> {
        Ok(Self {
            stored: Stored::encoded(store, bytes)?,
        })
    }

    pub fn load(&self) -> Result<Arc<T>, Error> {
        self.stored.load()
    }

    pub fn bytes(&self) -> u64 {
        self.stored.bytes()
    }

    pub fn copy(&self) -> Option<Vec<u8>> {
        self.stored.copy()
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
