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
        let march = self.march();
        let composite = self.composite();
        let shadowing = self.shadowing();
        let Self {
            data,
            versions,
            content,
            ..
        } = self;
        let mut digest = Digest::new();
        digest.mix(march);
        digest.mix(composite);
        digest.mix(shadowing);
        digest.mix(content);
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

    pub(super) fn march(self) -> u64 {
        let Self {
            data,
            versions,
            channels,
            ..
        } = self;
        let mut digest = Digest::new();
        digest.mix(versions.topology());
        digest.mix(versions.classification());
        digest.mix(channels);
        for value in data.light {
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

    pub(super) fn composite(self) -> u64 {
        self.versions.appearance()
    }

    pub(super) fn shadowing(self) -> u64 {
        let mut digest = Digest::new();
        digest.real(self.data.march[1]);
        for value in self.data.light_reach {
            digest.real(value);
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

    pub(super) fn holds(self, versions: Versions) -> bool {
        self.topology == versions.topology() && self.classification == versions.classification()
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

#[cfg(test)]
mod tests {
    use super::*;
    use bytemuck::Zeroable;

    fn signature(data: &FrameData) -> Signature<'_> {
        Signature {
            data,
            versions: Versions::new(11, 22, 33, 44),
            channels: 55,
            content: 66,
        }
    }

    #[test]
    fn appearance_is_composite_only() {
        let data = FrameData::zeroed();
        let base = signature(&data);
        assert_eq!(base.composite(), 33);
        assert_ne!(base.march(), base.composite());
    }

    #[test]
    fn march_ignores_appearance_and_splats() {
        let data = FrameData::zeroed();
        let first = signature(&data).march();
        let restyled = Signature {
            versions: Versions::new(11, 22, 999, 777),
            ..signature(&data)
        };
        assert_eq!(restyled.march(), first);
        assert_ne!(restyled.composite(), signature(&data).composite());
    }

    #[test]
    fn march_tracks_classification_topology_channels() {
        let data = FrameData::zeroed();
        let first = signature(&data).march();
        for mutated in [
            Signature {
                versions: Versions::new(12, 22, 33, 44),
                ..signature(&data)
            },
            Signature {
                versions: Versions::new(11, 23, 33, 44),
                ..signature(&data)
            },
            Signature {
                channels: 56,
                ..signature(&data)
            },
        ] {
            assert_ne!(mutated.march(), first);
        }
    }

    #[test]
    fn march_tracks_volume_fields_but_not_shadow_fields() {
        let mut data = FrameData::zeroed();
        let first = signature(&data).march();
        data.light[0] = 1.0;
        assert_ne!(signature(&data).march(), first);
        let mut data = FrameData::zeroed();
        data.shading[2] = 0.5;
        assert_ne!(signature(&data).march(), first);
        let mut data = FrameData::zeroed();
        data.clip[3] = 7.0;
        assert_ne!(signature(&data).march(), first);
        let mut data = FrameData::zeroed();
        data.region_center[1] = 3.0;
        assert_ne!(signature(&data).march(), first);
        let mut data = FrameData::zeroed();
        data.slice[0] = 1.0;
        assert_ne!(signature(&data).march(), first);
        let mut data = FrameData::zeroed();
        data.march[2] = 4.0;
        assert_ne!(signature(&data).march(), first);
        let mut data = FrameData::zeroed();
        data.march[3] = 4.0;
        assert_ne!(signature(&data).march(), first);
        let mut data = FrameData::zeroed();
        data.light_reach[0] = 2.0;
        assert_eq!(signature(&data).march(), first);
        let mut data = FrameData::zeroed();
        data.march[1] = 1.0;
        assert_eq!(signature(&data).march(), first);
        data.march[0] = 2.0;
        assert_eq!(signature(&data).march(), first);
    }

    #[test]
    fn shadowing_tracks_only_shadow_inputs() {
        let mut data = FrameData::zeroed();
        let first = signature(&data).shadowing();
        data.march[1] = 1.0;
        assert_ne!(signature(&data).shadowing(), first);
        let mut data = FrameData::zeroed();
        data.light_reach[2] = 1.5;
        assert_ne!(signature(&data).shadowing(), first);
        let mut data = FrameData::zeroed();
        data.light[0] = 1.0;
        data.shading[0] = 1.0;
        data.clip[0] = 1.0;
        assert_eq!(signature(&data).shadowing(), first);
        assert_eq!(signature(&data).composite(), 33);
    }
}
