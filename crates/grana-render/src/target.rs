use wgpu::{
    BindGroup, BindGroupDescriptor, BindGroupEntry, BindGroupLayout, Device, Extent3d, RenderPass,
    Texture, TextureDescriptor, TextureDimension, TextureFormat, TextureUsages, TextureView,
    TextureViewDescriptor,
};
pub(crate) const SCENE_FORMAT: TextureFormat = TextureFormat::Rgba16Float;
pub(crate) const WIDE_FORMAT: TextureFormat = TextureFormat::Rgba32Float;
pub(crate) const NORMAL_FORMAT: TextureFormat = TextureFormat::Rg16Float;
pub(crate) const DEPTH_FORMAT: TextureFormat = TextureFormat::Depth32Float;
pub(crate) const PICK_FORMAT: TextureFormat = TextureFormat::Rg32Uint;
pub(crate) const VOLUME_DEPTH_FORMAT: TextureFormat = TextureFormat::R32Float;

pub(crate) struct SceneTarget {
    color: TextureView,
    depth: TextureView,
    depth_group: BindGroup,
    bytes: u64,
}

impl SceneTarget {
    pub(crate) fn new(device: &Device, depth_layout: &BindGroupLayout, size: [u32; 2]) -> Self {
        assert!(
            size[0] > 0 && size[1] > 0,
            "the scene target needs a non empty surface"
        );
        let color_texture = image(
            device,
            "grana.scene.color",
            size,
            SCENE_FORMAT,
            TextureUsages::RENDER_ATTACHMENT
                | TextureUsages::TEXTURE_BINDING
                | TextureUsages::COPY_SRC,
        );
        let color = view(&color_texture);
        let depth = attachment(
            device,
            "grana.scene.depth",
            size,
            DEPTH_FORMAT,
            TextureUsages::RENDER_ATTACHMENT | TextureUsages::TEXTURE_BINDING,
        );
        let depth_group = device.create_bind_group(&BindGroupDescriptor {
            label: Some("grana.scene.depth.group"),
            layout: depth_layout,
            entries: &[BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(&depth),
            }],
        });
        Self {
            color,
            depth,
            depth_group,
            bytes: Self::bytes_of(size),
        }
    }

    pub(crate) fn bytes_of(size: [u32; 2]) -> u64 {
        bytes(SCENE_FORMAT, size) + bytes(DEPTH_FORMAT, size)
    }

    pub(crate) fn bytes(&self) -> u64 {
        self.bytes
    }

    pub(crate) fn color(&self) -> &TextureView {
        &self.color
    }

    pub(crate) fn depth(&self) -> &TextureView {
        &self.depth
    }

    pub(crate) fn depth_group(&self) -> &BindGroup {
        &self.depth_group
    }
}

pub(crate) struct NormalTarget {
    view: TextureView,
    bytes: u64,
}

impl NormalTarget {
    pub(crate) fn new(device: &Device, size: [u32; 2]) -> Self {
        assert!(
            size[0] > 0 && size[1] > 0,
            "a normal target covers a positive surface"
        );
        let view = attachment(
            device,
            "grana.scene.normal",
            size,
            NORMAL_FORMAT,
            TextureUsages::RENDER_ATTACHMENT | TextureUsages::TEXTURE_BINDING,
        );
        Self {
            view,
            bytes: Self::bytes_of(size),
        }
    }

    pub(crate) fn bytes_of(size: [u32; 2]) -> u64 {
        bytes(NORMAL_FORMAT, size)
    }

    pub(crate) fn view(&self) -> &TextureView {
        &self.view
    }

    pub(crate) fn bytes(&self) -> u64 {
        self.bytes
    }
}

pub(crate) struct Volume {
    group: BindGroup,
    output: BindGroup,
    bytes: u64,
}

impl Volume {
    pub(crate) fn new(device: &Device, layouts: &crate::layout::Layouts, size: [u32; 2]) -> Self {
        assert!(
            size[0] > 0 && size[1] > 0,
            "a volume target covers a positive surface"
        );
        let depth = image(
            device,
            "grana.volume.depth",
            size,
            VOLUME_DEPTH_FORMAT,
            TextureUsages::TEXTURE_BINDING
                | TextureUsages::STORAGE_BINDING
                | TextureUsages::COPY_SRC,
        );
        let colour = image(
            device,
            "grana.volume.colour",
            size,
            SCENE_FORMAT,
            TextureUsages::TEXTURE_BINDING | TextureUsages::STORAGE_BINDING,
        );
        let depth_view = view(&depth);
        let colour_view = view(&colour);
        let group = device.create_bind_group(&BindGroupDescriptor {
            label: Some("grana.volume.group"),
            layout: &layouts.volume_read,
            entries: &[
                BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&depth_view),
                },
                BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&colour_view),
                },
            ],
        });
        let output = device.create_bind_group(&BindGroupDescriptor {
            label: Some("grana.volume.output.group"),
            layout: &layouts.volume_output,
            entries: &[
                BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&depth_view),
                },
                BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&colour_view),
                },
            ],
        });
        Self {
            group,
            output,
            bytes: Self::bytes_of(size),
        }
    }

    pub(crate) fn bytes_of(size: [u32; 2]) -> u64 {
        bytes(VOLUME_DEPTH_FORMAT, size) + bytes(SCENE_FORMAT, size)
    }

    pub(crate) fn bytes(&self) -> u64 {
        self.bytes
    }

    pub(crate) fn group(&self) -> &BindGroup {
        &self.group
    }

    pub(crate) fn output(&self) -> &BindGroup {
        &self.output
    }
}

pub(crate) fn bytes(format: TextureFormat, size: [u32; 2]) -> u64 {
    let block = format
        .block_copy_size(None)
        .expect("a render target names its block size");
    u64::from(size[0]) * u64::from(size[1]) * u64::from(block)
}

pub(crate) fn image(
    device: &Device,
    label: &'static str,
    size: [u32; 2],
    format: TextureFormat,
    usage: TextureUsages,
) -> Texture {
    device.create_texture(&TextureDescriptor {
        label: Some(label),
        size: Extent3d {
            width: size[0],
            height: size[1],
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: TextureDimension::D2,
        format,
        usage,
        view_formats: &[],
    })
}

pub(crate) fn view(texture: &Texture) -> TextureView {
    texture.create_view(&TextureViewDescriptor::default())
}

pub(crate) fn attachment(
    device: &Device,
    label: &'static str,
    size: [u32; 2],
    format: TextureFormat,
    usage: TextureUsages,
) -> TextureView {
    view(&image(device, label, size, format, usage))
}

pub(crate) fn viewport(pass: &mut RenderPass<'_>, region: [u32; 4]) {
    let width = region[2].max(1);
    let height = region[3].max(1);
    pass.set_viewport(
        region[0] as f32,
        region[1] as f32,
        width as f32,
        height as f32,
        0.0,
        1.0,
    );
    pass.set_scissor_rect(region[0], region[1], width, height);
}
