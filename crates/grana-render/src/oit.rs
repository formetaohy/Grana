use wgpu::{
    BindGroup, BindGroupDescriptor, BindGroupEntry, BlendComponent, BlendFactor, BlendOperation,
    BlendState, Buffer, BufferUsages, ColorTargetState, ColorWrites, CommandEncoder, Device,
    Extent3d, TextureDescriptor, TextureDimension, TextureFormat, TextureUsages, TextureView,
    TextureViewDescriptor,
};

use crate::fragment::Fragment;
use crate::layout::Layouts;

pub(crate) fn prelude() -> String {
    format!(
        "const MAXIMUM_ENTRIES: u32 = {}u;\n",
        crate::fragment::LAYER_LIMIT + 1
    )
}

pub(crate) const RESIDUAL_COLOR_FORMAT: TextureFormat = TextureFormat::Rgba16Float;
pub(crate) const RESIDUAL_MOMENT_FORMAT: TextureFormat = TextureFormat::Rgba16Float;

const RESIDUAL_ADD: BlendState = BlendState {
    color: BlendComponent {
        src_factor: BlendFactor::One,
        dst_factor: BlendFactor::One,
        operation: BlendOperation::Add,
    },
    alpha: BlendComponent {
        src_factor: BlendFactor::One,
        dst_factor: BlendFactor::One,
        operation: BlendOperation::Add,
    },
};

pub(crate) fn residual_targets() -> [Option<ColorTargetState>; 2] {
    [
        Some(ColorTargetState {
            format: RESIDUAL_COLOR_FORMAT,
            blend: Some(RESIDUAL_ADD),
            write_mask: ColorWrites::ALL,
        }),
        Some(ColorTargetState {
            format: RESIDUAL_MOMENT_FORMAT,
            blend: Some(RESIDUAL_ADD),
            write_mask: ColorWrites::ALL,
        }),
    ]
}

pub(crate) fn key_targets() -> [Option<ColorTargetState>; 2] {
    [RESIDUAL_COLOR_FORMAT, RESIDUAL_MOMENT_FORMAT].map(|format| {
        Some(ColorTargetState {
            format,
            blend: None,
            write_mask: ColorWrites::empty(),
        })
    })
}

pub(crate) struct Oit {
    keys: Buffer,
    _colors: Buffer,
    residual_color: TextureView,
    residual_moment: TextureView,
    write_group: BindGroup,
    read_group: BindGroup,
    fragment: Fragment,
}

impl Oit {
    pub(crate) fn new(device: &Device, layouts: &Layouts, fragment: Fragment) -> Self {
        let size = fragment.size();
        let keys = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("grana.oit.keys"),
            size: fragment.keys().max(4),
            usage: BufferUsages::STORAGE | BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let colors = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("grana.oit.colors"),
            size: fragment.colors().max(8),
            usage: BufferUsages::STORAGE | BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        let residual_color = residual(
            device,
            "grana.oit.residual.color",
            RESIDUAL_COLOR_FORMAT,
            size,
        );
        let residual_moment = residual(
            device,
            "grana.oit.residual.moment",
            RESIDUAL_MOMENT_FORMAT,
            size,
        );
        let write_group = device.create_bind_group(&BindGroupDescriptor {
            label: Some("grana.oit.write.group"),
            layout: &layouts.oit_write,
            entries: &[
                BindGroupEntry {
                    binding: 0,
                    resource: keys.as_entire_binding(),
                },
                BindGroupEntry {
                    binding: 1,
                    resource: colors.as_entire_binding(),
                },
            ],
        });
        let read_group = device.create_bind_group(&BindGroupDescriptor {
            label: Some("grana.oit.read.group"),
            layout: &layouts.oit_read,
            entries: &[
                BindGroupEntry {
                    binding: 0,
                    resource: keys.as_entire_binding(),
                },
                BindGroupEntry {
                    binding: 1,
                    resource: colors.as_entire_binding(),
                },
                BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::TextureView(&residual_color),
                },
                BindGroupEntry {
                    binding: 4,
                    resource: wgpu::BindingResource::TextureView(&residual_moment),
                },
            ],
        });
        Self {
            keys,
            _colors: colors,
            residual_color,
            residual_moment,
            write_group,
            read_group,
            fragment,
        }
    }

    pub(crate) fn fits(&self, fragment: Fragment) -> bool {
        self.fragment == fragment
    }

    pub(crate) fn layers(&self) -> u32 {
        self.fragment.layers()
    }

    pub(crate) fn bytes(&self) -> u64 {
        self.fragment.bytes()
    }

    pub(crate) fn write_group(&self) -> &BindGroup {
        &self.write_group
    }

    pub(crate) fn read_group(&self) -> &BindGroup {
        &self.read_group
    }

    pub(crate) fn residual_color(&self) -> &TextureView {
        &self.residual_color
    }

    pub(crate) fn residual_moment(&self) -> &TextureView {
        &self.residual_moment
    }

    pub(crate) fn begin(&mut self, encoder: &mut CommandEncoder) {
        encoder.clear_buffer(&self.keys, 0, None);
    }
}

fn residual(
    device: &Device,
    label: &'static str,
    format: TextureFormat,
    size: [u32; 2],
) -> TextureView {
    device
        .create_texture(&TextureDescriptor {
            label: Some(label),
            size: Extent3d {
                width: size[0].max(1),
                height: size[1].max(1),
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: TextureDimension::D2,
            format,
            usage: TextureUsages::RENDER_ATTACHMENT | TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        })
        .create_view(&TextureViewDescriptor::default())
}
