use std::sync::Arc;

use crate::label::Labels;
use crate::splat::Splats;
use grana_core::{Projection, TransferFunction};
use grana_display::{Material, Shading};
use grana_geometry::PackedMesh;

pub use grana_geometry::Digest;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct LayerKey {
    owner: u64,
    part: u32,
    detail: u16,
}

impl LayerKey {
    pub fn new(owner: u64, part: u32, detail: u16) -> Self {
        Self {
            owner,
            part,
            detail,
        }
    }

    pub fn owner(self) -> u64 {
        self.owner
    }

    pub fn part(self) -> u32 {
        self.part
    }

    pub fn detail(self) -> u16 {
        self.detail
    }

    pub fn digest(self) -> u64 {
        let mut key = Digest::new();
        key.mix(self.owner);
        key.mix(u64::from(self.part));
        key.mix(u64::from(self.detail));
        key.finish()
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Versions {
    topology: u64,
    classification: u64,
    appearance: u64,
    splats: u64,
}

impl Versions {
    pub fn new(topology: u64, classification: u64, appearance: u64, splats: u64) -> Self {
        Self {
            topology,
            classification,
            appearance,
            splats,
        }
    }

    pub fn topology(self) -> u64 {
        self.topology
    }

    pub fn classification(self) -> u64 {
        self.classification
    }

    pub fn appearance(self) -> u64 {
        self.appearance
    }

    pub fn splats(self) -> u64 {
        self.splats
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Style {
    color: [f32; 3],
    visible: bool,
    opacity: f32,
    roughness: f32,
    metallic: f32,
}

impl Style {
    pub fn new(color: [f32; 3], visible: bool, opacity: f32) -> Self {
        assert!(
            color.iter().all(|value| (0.0..=1.0).contains(value)),
            "a style color is an srgb triple"
        );
        assert!(
            (0.0..=1.0).contains(&opacity),
            "a style opacity lies in the unit interval"
        );
        Self {
            color,
            visible,
            opacity,
            roughness: Material::DEFAULT.roughness(),
            metallic: Material::DEFAULT.metallic(),
        }
    }

    pub fn color(self) -> [f32; 3] {
        self.color
    }

    pub fn visible(self) -> bool {
        self.visible
    }

    pub fn opacity(self) -> f32 {
        self.opacity
    }

    pub fn transparent(self) -> bool {
        self.opacity < 1.0
    }

    pub fn roughness(self) -> f32 {
        self.roughness
    }

    pub fn metallic(self) -> f32 {
        self.metallic
    }

    pub fn with_material(self, material: Material) -> Self {
        Self {
            roughness: material.roughness(),
            metallic: material.metallic(),
            ..self
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct ChannelRow {
    pub(crate) visible: bool,
    pub(crate) opacity: f32,
    pub(crate) projection: Projection,
    pub(crate) intensity: grana_core::Intensity,
    pub(crate) gamma: f32,
    pub(crate) equalized: bool,
    pub(crate) histogram: Option<std::sync::Arc<grana_core::Histogram>>,
    pub(crate) transfer: TransferFunction,
    pub(crate) transfer_digest: u64,
    pub(crate) labels: Option<Labels>,
}

pub struct ChannelRowParts {
    pub visible: bool,
    pub opacity: f32,
    pub projection: Projection,
    pub intensity: grana_core::Intensity,
    pub gamma: f32,
    pub equalized: bool,
    pub histogram: Option<std::sync::Arc<grana_core::Histogram>>,
    pub transfer: TransferFunction,
    pub transfer_digest: u64,
    pub labels: Option<Labels>,
}

impl ChannelRow {
    pub fn new(parts: ChannelRowParts) -> Self {
        let ChannelRowParts {
            visible,
            opacity,
            projection,
            intensity,
            gamma,
            equalized,
            histogram,
            transfer,
            transfer_digest,
            labels,
        } = parts;
        Self {
            visible,
            opacity,
            projection,
            intensity,
            gamma,
            equalized,
            histogram,
            transfer,
            transfer_digest,
            labels,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LayerShape {
    Mesh,
    PolygonFill,
    PolygonOutline,
}

#[derive(Clone)]
pub struct Layer {
    pub(crate) key: LayerKey,
    pub(crate) geometry: u64,
    pub(crate) look: u64,
    pub(crate) mesh: Arc<PackedMesh>,
    pub(crate) styles: Arc<[Style]>,
    pub(crate) style_base: u32,
    pub(crate) shape: LayerShape,
}

impl Layer {
    pub fn new(
        key: LayerKey,
        geometry: u64,
        look: u64,
        mesh: Arc<PackedMesh>,
        styles: Arc<[Style]>,
        style_base: u32,
    ) -> Self {
        assert_eq!(
            styles.len(),
            mesh.object_count(),
            "every mesh object carries one style"
        );
        assert!(
            u64::from(style_base) + styles.len() as u64 <= u64::from(u32::MAX),
            "a layer names its style rows within u32"
        );
        Self {
            key,
            geometry,
            look,
            mesh,
            styles,
            style_base,
            shape: LayerShape::Mesh,
        }
    }

    pub fn with_shape(mut self, shape: LayerShape) -> Self {
        self.shape = shape;
        self
    }

    pub fn shape(&self) -> LayerShape {
        self.shape
    }

    pub fn objects(&self) -> usize {
        self.styles.len()
    }

    pub fn key(&self) -> LayerKey {
        self.key
    }

    pub fn geometry(&self) -> u64 {
        self.geometry
    }

    pub fn look(&self) -> u64 {
        self.look
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Overlay<'a> {
    key: u64,
    size: [u32; 2],
    pixels: &'a [u8],
    corners: [[f32; 3]; 4],
    tint: [f32; 3],
    opacity: f32,
}

impl<'a> Overlay<'a> {
    pub fn new(
        key: u64,
        size: [u32; 2],
        pixels: &'a [u8],
        corners: [[f32; 3]; 4],
        tint: [f32; 3],
        opacity: f32,
    ) -> Self {
        assert!(
            size[0] > 0 && size[1] > 0,
            "an overlay image covers at least one pixel"
        );
        assert_eq!(
            pixels.len(),
            size[0] as usize * size[1] as usize * 4,
            "an overlay image holds four bytes per pixel"
        );
        assert!(
            corners.iter().flatten().all(|value| value.is_finite()),
            "an overlay image lies at finite corners"
        );
        assert!(
            tint.iter().all(|value| (0.0..=1.0).contains(value)),
            "an overlay tint is a linear rgb triple"
        );
        assert!(
            opacity.is_finite() && (0.0..=1.0).contains(&opacity),
            "an overlay fades by a bounded opacity"
        );
        Self {
            key,
            size,
            pixels,
            corners,
            tint,
            opacity,
        }
    }

    pub fn key(&self) -> u64 {
        self.key
    }

    pub fn size(&self) -> [u32; 2] {
        self.size
    }

    pub fn pixels(&self) -> &'a [u8] {
        self.pixels
    }

    pub fn corners(&self) -> [[f32; 3]; 4] {
        self.corners
    }

    pub fn tint(&self) -> [f32; 3] {
        self.tint
    }

    pub fn opacity(&self) -> f32 {
        self.opacity
    }

    pub fn digest(&self) -> u64 {
        let mut digest = Digest::new();
        digest.mix(self.key);
        digest.mix(u64::from(self.size[0]) | (u64::from(self.size[1]) << 32));
        for corner in self.corners {
            for value in corner {
                digest.real(value);
            }
        }
        for value in self.tint {
            digest.real(value);
        }
        digest.real(self.opacity);
        digest.finish()
    }
}

pub fn overlay_digest(overlays: &[Overlay<'_>]) -> u64 {
    let mut digest = Digest::new();
    digest.mix(overlays.len() as u64);
    for overlay in overlays {
        digest.mix(overlay.digest());
    }
    digest.finish()
}

pub struct SceneFrame<'a> {
    pub(crate) versions: Versions,
    pub(crate) channels: &'a [ChannelRow],
    pub(crate) shading: Shading,
    pub(crate) layers: &'a [Layer],
    pub(crate) splats: Splats<'a>,
    pub(crate) overlays: &'a [Overlay<'a>],
}

impl<'a> SceneFrame<'a> {
    pub(crate) fn direct_color(&self) -> bool {
        let mut visible = false;
        for row in self.channels {
            if row.visible && row.opacity > 0.0 {
                visible = true;
                if row.projection != grana_core::Projection::Additive {
                    return false;
                }
            }
        }
        visible
    }
}

impl<'a> SceneFrame<'a> {
    pub fn new(
        versions: Versions,
        channels: &'a [ChannelRow],
        shading: Shading,
        layers: &'a [Layer],
        splats: Splats<'a>,
        overlays: &'a [Overlay<'a>],
    ) -> Self {
        Self {
            versions,
            channels,
            shading,
            layers,
            splats,
            overlays,
        }
    }
}
