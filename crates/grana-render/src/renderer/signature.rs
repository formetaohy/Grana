use super::*;
use crate::schema::{Digest, Layer, Versions};
use crate::window::Window;

#[derive(Clone, Copy)]
pub(super) struct Signature<'a> {
    pub(super) data: &'a FrameData,
    pub(super) versions: Versions,
    pub(super) channels: u64,
    pub(super) content: u64,
}

impl Signature<'_> {
    pub(super) fn frame(
        self,
        window: Window,
        time: u32,
        size: [u32; 2],
        viewport: [u32; 4],
        exposure: f32,
        transparent: bool,
    ) -> u64 {
        let classification = self.classification();
        let appearance = self.appearance();
        let Self {
            data,
            versions,
            channels,
            content,
        } = self;
        let mut digest = Digest::new();
        digest.mix(classification);
        digest.mix(appearance);
        digest.mix(content);
        digest.mix(channels);
        digest.mix(versions.splats());
        digest.mix(lens(data));
        for axis in data.view_projection {
            for value in axis {
                digest.real(value);
            }
        }
        digest.mix(window.target as u64);
        digest.mix(window.last as u64);
        digest.mix(window.pin as u64);
        digest.mix(window.capacity as u64);
        digest.mix(u64::from(time));
        digest.mix(u64::from(size[0]));
        digest.mix(u64::from(size[1]));
        for value in viewport {
            digest.mix(u64::from(value));
        }
        digest.real(exposure);
        digest.flag(transparent);
        let stamp = digest.finish();
        std::num::NonZeroU64::new(stamp).map_or(1, std::num::NonZeroU64::get)
    }

    pub(super) fn classification(self) -> u64 {
        let Self { data, versions, .. } = self;
        let mut digest = Digest::new();
        digest.mix(versions.classification());
        digest.real(data.march[1]);
        digest.finish()
    }

    pub(super) fn appearance(self) -> u64 {
        let Self {
            data,
            versions,
            channels,
            ..
        } = self;
        let mut digest = Digest::new();
        digest.mix(versions.appearance());
        digest.mix(channels);
        for value in data.light {
            digest.real(value);
        }
        for value in data.light_reach {
            digest.real(value);
        }
        for value in data.shading {
            digest.real(value);
        }
        for value in data.region_center {
            digest.real(value);
        }
        for axis in data.region_axis {
            for value in axis {
                digest.real(value);
            }
        }
        for value in data.clip {
            digest.real(value);
        }
        for value in data.slice {
            digest.real(value);
        }
        for value in data.slice_view {
            digest.real(value);
        }
        for value in &data.march[2..] {
            digest.real(*value);
        }
        digest.finish()
    }
}

pub(super) fn lens(data: &FrameData) -> u64 {
    let mut digest = Digest::new();
    digest.real(data.projection[0]);
    digest.real(data.lens[2]);
    digest.real(data.lens[3]);
    digest.finish()
}

pub(super) fn digest(words: &[u64]) -> u64 {
    let mut digest = Digest::new();
    digest.mix(words.len() as u64);
    for word in words {
        digest.mix(*word);
    }
    digest.finish()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct ShadowKeys {
    objects: u64,
}

impl ShadowKeys {
    pub(super) fn of(layers: u64, space: &ShadowSpace) -> Self {
        Self {
            objects: digest(&[layers, space.digest()]),
        }
    }

    pub(super) fn objects(self) -> u64 {
        self.objects
    }
}

pub(super) fn shadow_visibility(layers: &[Layer]) -> u64 {
    let mut digest = Digest::new();
    for layer in layers {
        for style in layer.styles.iter() {
            digest.flag(style.visible());
        }
    }
    digest.finish()
}

#[derive(Clone, Copy)]
pub(super) struct SceneSummary {
    topology: u64,
    classification: u64,
    bounds: (Vec3, Vec3),
    visibility: u64,
}

impl SceneSummary {
    pub(super) fn of(scene: &SceneFrame<'_>, world: Vec3) -> Self {
        Self {
            topology: scene.versions.topology(),
            classification: scene.versions.classification(),
            bounds: surface_bounds(scene, world),
            visibility: shadow_visibility(scene.layers),
        }
    }

    pub(super) fn holds(self, versions: Versions, visibility: u64) -> bool {
        self.topology == versions.topology()
            && self.classification == versions.classification()
            && self.visibility == visibility
    }

    pub(super) fn bounds(self) -> (Vec3, Vec3) {
        self.bounds
    }

    pub(super) fn visibility(self) -> u64 {
        self.visibility
    }
}

fn surface_bounds(scene: &SceneFrame<'_>, world: Vec3) -> (Vec3, Vec3) {
    let mut low = -0.5 * world;
    let mut high = 0.5 * world;
    for layer in scene.layers {
        for (object, group) in layer.mesh.groups().iter().enumerate() {
            if !layer.styles[object].visible() {
                continue;
            }
            let object_low = Vec3::from(group.min());
            let object_high = object_low + UNIT * Vec3::from(group.scale());
            low = low.min(object_low);
            high = high.max(object_high);
        }
    }
    (low, high)
}

pub(super) fn channel_style(channels: &[crate::ChannelRow]) -> u64 {
    let mut key = Digest::new();
    key.mix(channels.len() as u64);
    for channel in channels {
        let mut row = Digest::new();
        row.flag(channel.visible);
        row.real(channel.opacity);
        row.mix(channel.projection.index() as u64);
        row.real(channel.intensity.min());
        row.real(channel.intensity.max());
        row.real(channel.gamma);
        row.flag(channel.equalized);
        match &channel.histogram {
            Some(histogram) => {
                row.flag(true);
                row.mix(histogram.digest());
            }
            None => row.flag(false),
        }
        row.mix(channel.transfer_digest);
        for labels in channel.labels.iter() {
            row.mix(labels.digest());
        }
        key.mix(row.finish());
    }
    key.finish()
}
