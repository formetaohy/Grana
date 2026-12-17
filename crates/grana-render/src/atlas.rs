use wgpu::{
    BindGroup, BindGroupDescriptor, BindGroupEntry, BindGroupLayout, BindingResource,
    BufferBinding, CommandEncoder, Device, Extent3d, Sampler, TexelCopyTextureInfo, Texture,
    TextureAspect, TextureDescriptor, TextureDimension, TextureFormat, TextureUsages, TextureView,
    TextureViewDescriptor, TextureViewDimension,
};

use grana_gpu::{Claim, Transfer};
use grana_volume::CHANNEL_LIMIT;
use grana_volume::PADDED_SIDE;
use grana_volume::{ChannelInfo, Depth, PACK_LIMIT, PackLayout};

use crate::book::Book;
pub(crate) use crate::book::{Journaled, ResidentBrick, Standing};
use crate::label_store::{self, LabelStore};

fn pack_format(components: usize, depth: Depth) -> TextureFormat {
    match (components, depth) {
        (1, Depth::Byte) => TextureFormat::R8Unorm,
        (2, Depth::Byte) => TextureFormat::Rg8Unorm,
        (3 | 4, Depth::Byte) => TextureFormat::Rgba8Unorm,
        (1, Depth::Word) => TextureFormat::R16Unorm,
        (2, Depth::Word) => TextureFormat::Rg16Unorm,
        (3 | 4, Depth::Word) => TextureFormat::Rgba16Unorm,
        _ => unreachable!("a channel pack holds one to four channels"),
    }
}

pub(crate) fn bytes(slots: crate::slots::Slots, channels: &[ChannelInfo]) -> u64 {
    let capacity = slots.capacity();
    let texels = capacity as u64 * u64::from(PADDED_SIDE).pow(3);
    let packing = PackLayout::of(channels);
    let scalar = packing
        .packs()
        .iter()
        .filter(|spec| !spec.is_label())
        .map(|spec| texels * spec.texel_bytes() as u64)
        .sum::<u64>();
    scalar + label_store::bytes(capacity, packing.has_labels(), 1)
}

pub(crate) struct AtlasBinding<'a> {
    pub layout: &'a BindGroupLayout,
    pub dummy: &'a TextureView,
    pub sampler: &'a Sampler,
}

pub(crate) struct Atlas {
    textures: Vec<Option<Texture>>,
    views: Vec<Option<TextureView>>,
    group: BindGroup,
    slot_grid: [u32; 3],
    scalar_bytes: u64,
    texel_bytes: [u32; PACK_LIMIT],
    book: Book,
    label: LabelStore,
}

impl std::ops::Deref for Atlas {
    type Target = Book;

    fn deref(&self) -> &Book {
        &self.book
    }
}

impl std::ops::DerefMut for Atlas {
    fn deref_mut(&mut self) -> &mut Book {
        &mut self.book
    }
}

impl Atlas {
    pub(crate) fn new(
        device: &Device,
        binding: AtlasBinding<'_>,
        channels: &[ChannelInfo],
        slots: crate::slots::Slots,
    ) -> Self {
        let AtlasBinding {
            layout,
            dummy,
            sampler,
        } = binding;
        let channel_count = channels.len();
        let slot_side = PADDED_SIDE;
        assert!(
            (1..=CHANNEL_LIMIT).contains(&channel_count),
            "an atlas binds one to {} channels",
            CHANNEL_LIMIT
        );
        let slot_grid = slots.grid();
        let capacity = slots.capacity();
        let dims = slot_grid.map(|count| count * slot_side);
        let packing = PackLayout::of(channels);
        let packs = packing.pack_count();
        let mut textures = Vec::with_capacity(packs);
        let mut views = Vec::with_capacity(packs);
        for spec in packing.packs() {
            if spec.is_label() {
                textures.push(None);
                views.push(None);
                continue;
            }
            let texture = device.create_texture(&TextureDescriptor {
                label: Some("grana.atlas"),
                size: wgpu::Extent3d {
                    width: dims[0],
                    height: dims[1],
                    depth_or_array_layers: dims[2],
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: TextureDimension::D3,
                format: pack_format(spec.channels().len(), spec.depth()),
                usage: TextureUsages::TEXTURE_BINDING
                    | TextureUsages::COPY_DST
                    | TextureUsages::COPY_SRC,
                view_formats: &[],
            });
            let view = texture.create_view(&TextureViewDescriptor {
                label: Some("grana.atlas.view"),
                dimension: Some(TextureViewDimension::D3),
                ..Default::default()
            });
            textures.push(Some(texture));
            views.push(Some(view));
        }
        let label = LabelStore::new(device, capacity, packing.has_labels(), 1);
        let group = atlas_group(device, layout, dummy, sampler, &views, &label);
        let texels = capacity as u64 * u64::from(PADDED_SIDE).pow(3);
        let scalar_bytes = packing
            .packs()
            .iter()
            .filter(|spec| !spec.is_label())
            .map(|spec| texels * spec.texel_bytes() as u64)
            .sum::<u64>();
        Self {
            textures,
            views,
            group,
            slot_grid,
            scalar_bytes,
            texel_bytes: std::array::from_fn(|pack| {
                let spec = &packing.packs()[pack.min(packs - 1)];
                match spec.is_label() {
                    true => 0,
                    false => spec.texel_bytes() as u32,
                }
            }),
            book: Book::new(capacity),
            label,
        }
    }

    pub(crate) fn texel_bytes(&self, pack: usize) -> u32 {
        self.texel_bytes[pack]
    }

    pub(crate) fn bytes(&self) -> u64 {
        self.scalar_bytes + self.label.bytes()
    }

    pub(crate) fn group(&self) -> &BindGroup {
        &self.group
    }

    pub(crate) fn label(&self) -> &LabelStore {
        &self.label
    }

    pub(crate) fn label_mut(&mut self) -> &mut LabelStore {
        &mut self.label
    }

    pub(crate) fn label_segments(&self) -> usize {
        self.label.segments()
    }

    pub(crate) fn ensure_label_segments(
        &mut self,
        device: &Device,
        layout: &BindGroupLayout,
        dummy: &TextureView,
        sampler: &Sampler,
        need: usize,
        claim: &mut Claim,
    ) -> (bool, bool) {
        let (changed, complete) = self.label.grow(device, need, claim);
        if changed {
            self.group = atlas_group(device, layout, dummy, sampler, &self.views, &self.label);
        }
        (changed, complete)
    }

    pub(crate) fn publish_labels(&mut self, transfer: &mut Transfer, encoder: &mut CommandEncoder) {
        self.label.publish(transfer, encoder);
    }

    pub(crate) fn reset(&mut self) {
        self.book.reset();
        self.label.clear();
    }

    pub(crate) fn slot_grid(&self) -> [u32; 3] {
        self.slot_grid
    }

    pub(crate) fn copy_slot(&self, encoder: &mut CommandEncoder, slot: u32, target: &Atlas) {
        assert_eq!(
            self.textures.len(),
            target.textures.len(),
            "a carried atlas keeps the packs of the atlas it came from"
        );
        let source = self.origin(slot);
        let destination = target.origin(slot);
        let extent = Extent3d {
            width: PADDED_SIDE,
            height: PADDED_SIDE,
            depth_or_array_layers: PADDED_SIDE,
        };
        for (texture, held) in self.textures.iter().zip(&target.textures) {
            if let (Some(texture), Some(held)) = (texture, held) {
                encoder.copy_texture_to_texture(
                    TexelCopyTextureInfo {
                        texture,
                        mip_level: 0,
                        origin: source,
                        aspect: TextureAspect::All,
                    },
                    TexelCopyTextureInfo {
                        texture: held,
                        mip_level: 0,
                        origin: destination,
                        aspect: TextureAspect::All,
                    },
                    extent,
                );
            }
        }
    }

    pub(crate) fn texture(&self, pack: usize) -> &Texture {
        assert!(
            pack < self.textures.len(),
            "a brick pack names one of the atlas textures"
        );
        self.textures[pack]
            .as_ref()
            .expect("a scalar brick pack names a scalar atlas texture")
    }

    pub(crate) fn origin(&self, slot: u32) -> wgpu::Origin3d {
        assert!(
            (slot as usize) < self.slots(),
            "a brick slot lies inside the atlas"
        );
        let origin = slot_origin(slot, self.slot_grid);
        wgpu::Origin3d {
            x: origin[0],
            y: origin[1],
            z: origin[2],
        }
    }
}

fn atlas_group(
    device: &Device,
    layout: &BindGroupLayout,
    dummy: &TextureView,
    sampler: &Sampler,
    views: &[Option<TextureView>],
    label: &LabelStore,
) -> BindGroup {
    let mut bindings = Vec::with_capacity(PACK_LIMIT);
    for view in views {
        bindings.push(view.as_ref().unwrap_or(dummy));
    }
    bindings.resize(PACK_LIMIT, dummy);
    let descriptor = wgpu::BufferBinding {
        buffer: label.descriptor_buffer(),
        offset: 0,
        size: None,
    };
    let segment = |index: usize| BufferBinding {
        buffer: label.segment_buffer(index),
        offset: 0,
        size: None,
    };
    device.create_bind_group(&BindGroupDescriptor {
        label: Some("grana.atlas.group"),
        layout,
        entries: &[
            BindGroupEntry {
                binding: 0,
                resource: BindingResource::TextureViewArray(&bindings),
            },
            BindGroupEntry {
                binding: 1,
                resource: BindingResource::Sampler(sampler),
            },
            BindGroupEntry {
                binding: 2,
                resource: BindingResource::Buffer(descriptor),
            },
            BindGroupEntry {
                binding: 3,
                resource: BindingResource::Buffer(segment(0)),
            },
            BindGroupEntry {
                binding: 4,
                resource: BindingResource::Buffer(segment(1)),
            },
            BindGroupEntry {
                binding: 5,
                resource: BindingResource::Buffer(segment(2)),
            },
            BindGroupEntry {
                binding: 6,
                resource: BindingResource::Buffer(segment(3)),
            },
        ],
    })
}

fn slot_origin(slot: u32, slot_grid: [u32; 3]) -> [u32; 3] {
    let layer = slot / (slot_grid[0] * slot_grid[1]);
    let remainder = slot % (slot_grid[0] * slot_grid[1]);
    let row = remainder / slot_grid[0];
    let column = remainder % slot_grid[0];
    [column * PADDED_SIDE, row * PADDED_SIDE, layer * PADDED_SIDE]
}
