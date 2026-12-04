use wgpu::{
    BindGroup, BindGroupDescriptor, BindGroupEntry, BindGroupLayout, Buffer, CommandEncoder,
    Device, Extent3d, Queue, RenderPass, TexelCopyBufferLayout, TexelCopyTextureInfo, Texture,
    TextureAspect, TextureDescriptor, TextureDimension, TextureFormat, TextureUsages, TextureView,
    TextureViewDescriptor,
};
pub(crate) const SCENE_FORMAT: TextureFormat = TextureFormat::Rgba16Float;
pub(crate) const WIDE_FORMAT: TextureFormat = TextureFormat::Rgba32Float;
pub(crate) const NORMAL_FORMAT: TextureFormat = TextureFormat::Rg16Float;
pub(crate) const DEPTH_FORMAT: TextureFormat = TextureFormat::Depth32Float;
pub(crate) const PICK_FORMAT: TextureFormat = TextureFormat::Rg32Uint;
pub(crate) const VOLUME_RADIANCE_FORMAT: TextureFormat = TextureFormat::Rgba32Float;
pub(crate) const VOLUME_SURFACE_FORMAT: TextureFormat = TextureFormat::Rg32Float;
pub(crate) const VOLUME_NORMAL_FORMAT: TextureFormat = TextureFormat::Rgba16Float;
pub(crate) const VOLUME_AMBIENT_FORMAT: TextureFormat = TextureFormat::Rgba16Float;

pub(crate) struct SceneTarget {
    color: TextureView,
    depth: TextureView,
    depth_group: BindGroup,
    bytes: u64,
}

impl SceneTarget {
    pub fn new(device: &Device, depth_layout: &BindGroupLayout, size: [u32; 2]) -> Self {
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
            bytes: bytes(SCENE_FORMAT, size) + bytes(DEPTH_FORMAT, size),
        }
    }

    pub fn bytes(&self) -> u64 {
        self.bytes
    }

    pub fn color(&self) -> &TextureView {
        &self.color
    }

    pub fn depth(&self) -> &TextureView {
        &self.depth
    }

    pub fn depth_group(&self) -> &BindGroup {
        &self.depth_group
    }
}

pub(crate) struct NormalTarget {
    view: TextureView,
    bytes: u64,
}

impl NormalTarget {
    pub fn new(device: &Device, size: [u32; 2]) -> Self {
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
            bytes: bytes(NORMAL_FORMAT, size),
        }
    }

    pub fn view(&self) -> &TextureView {
        &self.view
    }

    pub fn bytes(&self) -> u64 {
        self.bytes
    }
}

pub(crate) struct Volume {
    textures: [Texture; LAYERS],
    views: [TextureView; LAYERS],
    group: BindGroup,
    carry: Option<Carry>,
    tau: Buffer,
    sweep: Option<Buffer>,
    size: [u32; 2],
}

const LAYERS: usize = 4;

const LAYER_FORMAT: [TextureFormat; LAYERS] = [
    VOLUME_RADIANCE_FORMAT,
    VOLUME_SURFACE_FORMAT,
    VOLUME_NORMAL_FORMAT,
    VOLUME_AMBIENT_FORMAT,
];

const LAYER_LABEL: [&str; LAYERS] = [
    "grana.volume.radiance",
    "grana.volume.surface",
    "grana.volume.normal",
    "grana.volume.ambient",
];

struct Carry {
    textures: [Texture; LAYERS],
    group: BindGroup,
}

impl Carry {
    fn new(device: &Device, layout: &BindGroupLayout, tau: &Buffer, size: [u32; 2]) -> Self {
        let textures = std::array::from_fn(|layer| {
            image(
                device,
                "grana.volume.carry",
                size,
                LAYER_FORMAT[layer],
                TextureUsages::TEXTURE_BINDING | TextureUsages::COPY_DST,
            )
        });
        let views = textures.iter().map(view).collect::<Vec<_>>();
        let group = group(device, layout, "grana.volume.carry.group", &views, tau);
        Self { textures, group }
    }

    fn bytes(size: [u32; 2]) -> u64 {
        LAYER_FORMAT.iter().map(|format| bytes(*format, size)).sum()
    }
}

fn group(
    device: &Device,
    layout: &BindGroupLayout,
    label: &'static str,
    views: &[TextureView],
    tau: &Buffer,
) -> BindGroup {
    assert_eq!(
        views.len(),
        LAYERS,
        "a volume group binds every accumulated layer"
    );
    let mut entries = (0..LAYERS)
        .map(|layer| BindGroupEntry {
            binding: layer as u32,
            resource: wgpu::BindingResource::TextureView(&views[layer]),
        })
        .collect::<Vec<_>>();
    entries.push(BindGroupEntry {
        binding: LAYERS as u32,
        resource: tau.as_entire_binding(),
    });
    device.create_bind_group(&BindGroupDescriptor {
        label: Some(label),
        layout,
        entries: &entries,
    })
}

impl Volume {
    pub fn new(device: &Device, layout: &BindGroupLayout, tau: &Buffer, size: [u32; 2]) -> Self {
        assert!(
            size[0] > 0 && size[1] > 0,
            "a volume target covers a positive surface"
        );
        let textures = std::array::from_fn(|layer| {
            image(
                device,
                LAYER_LABEL[layer],
                size,
                LAYER_FORMAT[layer],
                TextureUsages::RENDER_ATTACHMENT
                    | TextureUsages::TEXTURE_BINDING
                    | TextureUsages::COPY_SRC,
            )
        });
        let views = textures.iter().map(view).collect::<Vec<_>>();
        let group = group(device, layout, "grana.volume.group", &views, tau);
        Self {
            textures,
            views: views.try_into().expect("a volume target holds four views"),
            group,
            carry: None,
            tau: tau.clone(),
            sweep: None,
            size,
        }
    }

    pub fn bytes(&self) -> u64 {
        let base = LAYER_FORMAT
            .iter()
            .map(|format| bytes(*format, self.size))
            .sum::<u64>();
        let carry = match self.carry.is_some() {
            true => Carry::bytes(self.size),
            false => 0,
        };
        base + carry + self.sweep_bytes()
    }

    fn sweep_bytes(&self) -> u64 {
        self.sweep
            .as_ref()
            .map_or(0, |_| crate::sweep::bytes(self.size))
    }

    pub fn radiance(&self) -> &TextureView {
        &self.views[0]
    }

    pub fn ambient(&self) -> &TextureView {
        &self.views[3]
    }

    pub fn surface(&self) -> &TextureView {
        &self.views[1]
    }

    pub fn normal(&self) -> &TextureView {
        &self.views[2]
    }

    pub fn group(&self) -> &BindGroup {
        &self.group
    }

    pub fn reserve_carry(&mut self, device: &Device, layout: &BindGroupLayout) {
        let tau = self.tau.clone();
        let size = self.size;
        self.carry
            .get_or_insert_with(|| Carry::new(device, layout, &tau, size));
    }

    pub fn reserve_sweep(&mut self, device: &Device, layout: &BindGroupLayout, tau: &Buffer) {
        if self.sweep.is_some() {
            return;
        }
        self.sweep = Some(tau.clone());
        self.tau = tau.clone();
        self.rebind(device, layout);
    }

    pub fn drop_sweep(&mut self, device: &Device, layout: &BindGroupLayout, dummy: &Buffer) {
        if self.sweep.take().is_none() {
            return;
        }
        self.tau = dummy.clone();
        self.rebind(device, layout);
    }

    fn rebind(&mut self, device: &Device, layout: &BindGroupLayout) {
        let tau = self.tau.clone();
        let size = self.size;
        self.group = group(device, layout, "grana.volume.group", &self.views, &tau);
        if self.carry.is_some() {
            self.carry = Some(Carry::new(device, layout, &tau, size));
        }
    }

    pub fn drop_carry(&mut self) {
        self.carry = None;
    }

    pub fn carry(&self) -> &BindGroup {
        &self
            .carry
            .as_ref()
            .expect("a carried volume names its accumulation")
            .group
    }

    pub fn carried(&self) -> bool {
        self.carry.is_some()
    }

    pub fn copy_to_carry(&self, encoder: &mut CommandEncoder) {
        let carry = self
            .carry
            .as_ref()
            .expect("a carried volume holds its previous accumulation");
        let extent = Extent3d {
            width: self.size[0],
            height: self.size[1],
            depth_or_array_layers: 1,
        };
        for layer in 0..LAYERS {
            encoder.copy_texture_to_texture(
                TexelCopyTextureInfo {
                    texture: &self.textures[layer],
                    mip_level: 0,
                    origin: wgpu::Origin3d::ZERO,
                    aspect: TextureAspect::All,
                },
                TexelCopyTextureInfo {
                    texture: &carry.textures[layer],
                    mip_level: 0,
                    origin: wgpu::Origin3d::ZERO,
                    aspect: TextureAspect::All,
                },
                extent,
            );
        }
    }
}

pub(crate) struct Unreached {
    views: [TextureView; LAYERS],
    group: BindGroup,
}

impl Unreached {
    pub fn new(device: &Device, queue: &Queue, layout: &BindGroupLayout, tau: &Buffer) -> Self {
        let textures: [Texture; LAYERS] = std::array::from_fn(|layer| {
            let texture = device.create_texture(&TextureDescriptor {
                label: Some("grana.volume.unreached"),
                size: Extent3d {
                    width: 1,
                    height: 1,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: TextureDimension::D2,
                format: LAYER_FORMAT[layer],
                usage: TextureUsages::TEXTURE_BINDING | TextureUsages::COPY_DST,
                view_formats: &[],
            });
            let texel: [f32; 4] = match LAYER_FORMAT[layer] {
                VOLUME_SURFACE_FORMAT => [0.0, 1.0, 0.0, 0.0],
                VOLUME_RADIANCE_FORMAT => [0.0, 0.0, 0.0, 1.0],
                _ => [0.0; 4],
            };
            let stored = match LAYER_FORMAT[layer] {
                TextureFormat::Rgba16Float => texel
                    .iter()
                    .flat_map(|value| half::f16::from_f32(*value).to_le_bytes())
                    .collect::<Vec<u8>>(),
                _ => bytemuck::cast_slice(&texel).to_vec(),
            };
            queue.write_texture(
                TexelCopyTextureInfo {
                    texture: &texture,
                    mip_level: 0,
                    origin: wgpu::Origin3d::ZERO,
                    aspect: TextureAspect::All,
                },
                &stored,
                TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: None,
                    rows_per_image: None,
                },
                Extent3d {
                    width: 1,
                    height: 1,
                    depth_or_array_layers: 1,
                },
            );
            texture
        });
        let views = textures.iter().map(view).collect::<Vec<_>>();
        let group = group(device, layout, "grana.volume.unreached.group", &views, tau);
        Self {
            views: views
                .try_into()
                .expect("an unreached volume holds four views"),
            group,
        }
    }

    pub fn surface(&self) -> &TextureView {
        &self.views[1]
    }

    pub fn normal(&self) -> &TextureView {
        &self.views[2]
    }

    pub fn group(&self) -> &BindGroup {
        &self.group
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
