use glam::{Mat4, Vec3};
use wgpu::{
    BindGroup, BindGroupDescriptor, BindGroupEntry, BindingResource, CommandEncoder, Device,
    SamplerDescriptor, Texture, TextureDescriptor, TextureDimension, TextureFormat, TextureUsages,
    TextureView, TextureViewDescriptor,
};

use crate::layout::Layouts;

const OBJECT_SIDE: u32 = 2048;
const DEPTH_BIAS: f32 = 2.0 / OBJECT_SIDE as f32;
const NORMAL_OFFSET: f32 = 2.0;

#[derive(Clone, Copy, Debug)]
pub(crate) struct ShadowSpace {
    view: Mat4,
    inverse: Mat4,
    depth: f32,
    width: f32,
    height: f32,
}

impl ShadowSpace {
    pub(crate) fn new(light: Vec3, low: Vec3, high: Vec3) -> Self {
        assert!(
            light.is_finite() && light.length() > 1.0e-6,
            "a shadow space follows a finite light"
        );
        assert!(
            low.is_finite() && high.is_finite(),
            "a shadow space spans a finite box"
        );
        assert!(
            low.cmplt(high).all(),
            "a shadow space spans a positive world"
        );
        let light = light.normalize();
        let hint = if light.y.abs() > 0.9 {
            Vec3::X
        } else {
            Vec3::Y
        };
        let across = light.cross(hint).normalize();
        let upward = light.cross(across).normalize();
        let centre = 0.5 * (low + high);
        let half = 0.5 * (high - low);
        let width = 2.0 * half.dot(across.abs());
        let height = 2.0 * half.dot(upward.abs());
        let depth = 2.0 * half.dot(light.abs());
        assert!(
            depth > 1.0e-6 && width > 1.0e-6 && height > 1.0e-6,
            "a shadow space spans a positive world"
        );
        let view = Mat4::from_cols_array_2d(&[
            [across.x / width, upward.x / height, -light.x / depth, 0.0],
            [across.y / width, upward.y / height, -light.y / depth, 0.0],
            [across.z / width, upward.z / height, -light.z / depth, 0.0],
            [
                0.5 - centre.dot(across) / width,
                0.5 - centre.dot(upward) / height,
                0.5 + centre.dot(light) / depth,
                1.0,
            ],
        ]);
        Self {
            view,
            inverse: view.inverse(),
            depth,
            width,
            height,
        }
    }

    pub(crate) fn view(&self) -> Mat4 {
        self.view
    }

    pub(crate) fn inverse(&self) -> Mat4 {
        self.inverse
    }

    pub(crate) fn reach(&self) -> [f32; 4] {
        let texel = self.texel();
        [
            self.depth,
            DEPTH_BIAS,
            NORMAL_OFFSET * texel,
            texel / self.depth,
        ]
    }

    pub(crate) fn digest(&self) -> u64 {
        let mut key = 0x51_7c_c1_b7_27_22_0a_95u64;
        for column in self.view.to_cols_array() {
            key = key.rotate_left(9) ^ (column.to_bits() as u64);
        }
        key
    }

    pub(crate) fn texel(&self) -> f32 {
        self.width.max(self.height) / OBJECT_SIDE as f32
    }
}

pub(crate) fn bytes() -> u64 {
    u64::from(OBJECT_SIDE).pow(2) * size_of::<f32>() as u64
}

pub(crate) struct Shadow {
    objects: TextureView,
    read: BindGroup,
    object_key: Option<u64>,
}

impl Shadow {
    pub(crate) fn new(device: &Device, layouts: &Layouts) -> Self {
        let objects = depth(device, "grana.shadow.objects", OBJECT_SIDE);
        let read = group(device, layouts, &objects);
        Self {
            objects,
            read,
            object_key: None,
        }
    }

    pub(crate) fn object_key(&self) -> Option<u64> {
        self.object_key
    }

    pub(crate) fn set_object_key(&mut self, key: u64) {
        self.object_key = Some(key);
    }

    pub(crate) fn bytes(&self) -> u64 {
        bytes()
    }

    pub(crate) fn group(&self) -> &BindGroup {
        &self.read
    }

    pub(crate) fn objects(&self) -> &TextureView {
        &self.objects
    }

    pub(crate) fn clear_objects(&self, encoder: &mut CommandEncoder) {
        let _ = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("grana.shadow.objects.clear"),
            color_attachments: &[],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: &self.objects,
                depth_ops: Some(wgpu::Operations {
                    load: wgpu::LoadOp::Clear(1.0),
                    store: wgpu::StoreOp::Store,
                }),
                stencil_ops: None,
            }),
            ..Default::default()
        });
    }
}

fn group(device: &Device, layouts: &Layouts, objects: &TextureView) -> BindGroup {
    device.create_bind_group(&BindGroupDescriptor {
        label: Some("grana.shadow.group"),
        layout: &layouts.shadow,
        entries: &[
            BindGroupEntry {
                binding: 0,
                resource: BindingResource::TextureView(objects),
            },
            BindGroupEntry {
                binding: 1,
                resource: BindingResource::Sampler(&compare(device)),
            },
        ],
    })
}

fn depth(device: &Device, label: &str, side: u32) -> TextureView {
    let texture: Texture = device.create_texture(&TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d {
            width: side,
            height: side,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: TextureDimension::D2,
        format: TextureFormat::Depth32Float,
        usage: TextureUsages::TEXTURE_BINDING | TextureUsages::RENDER_ATTACHMENT,
        view_formats: &[],
    });
    texture.create_view(&TextureViewDescriptor {
        label: Some(label),
        ..Default::default()
    })
}

fn compare(device: &Device) -> wgpu::Sampler {
    device.create_sampler(&SamplerDescriptor {
        label: Some("grana.shadow.compare"),
        address_mode_u: wgpu::AddressMode::ClampToEdge,
        address_mode_v: wgpu::AddressMode::ClampToEdge,
        address_mode_w: wgpu::AddressMode::ClampToEdge,
        mag_filter: wgpu::FilterMode::Nearest,
        min_filter: wgpu::FilterMode::Nearest,
        compare: Some(wgpu::CompareFunction::LessEqual),
        ..Default::default()
    })
}
