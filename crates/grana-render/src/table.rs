use grana_gpu::Table;
use grana_volume::{
    CHANNEL_LIMIT, ChannelInfo, DisplayCurve, Intensity, PACK_LIMIT, PackLayout, Pyramid,
};
use wgpu::{
    BindGroup, BindGroupDescriptor, BindGroupEntry, BindGroupLayout, Buffer, BufferUsages,
    CommandEncoder, Device, util::DeviceExt,
};

use crate::frame::FrameData;
use crate::layout::Layouts;
use crate::schema::ChannelRow;
use grana_volume::TransferFunction;

const RAMP_ENTRIES: usize = 1024;

const TRANSPARENT_ALPHA: f32 = 0.999;

const MINIMUM_ALPHA: f32 = 1.0e-4;

const NEUTRAL_WORDS: usize = size_of::<FrameData>() / size_of::<u32>();

#[repr(C)]
#[derive(Clone, Copy, Debug, bytemuck::Pod, bytemuck::Zeroable)]
struct ChannelData {
    opacity: f32,
    start: f32,
    inverse: f32,
    threshold: f32,
    projection: f32,
    categorical: f32,
    label_identity: f32,
    palette_base: f32,
    palette_width: f32,
    noise_value: f32,
    noise_gradient: f32,
    zone_start: f32,
    zone_end: f32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, bytemuck::Pod, bytemuck::Zeroable)]
struct NeutralData {
    words: [u32; NEUTRAL_WORDS],
}

const _: () = {
    assert!(size_of::<ChannelData>() == 52);
    assert!(size_of::<NeutralData>() == size_of::<FrameData>());
};

#[derive(Clone, Copy, Debug)]
pub(crate) struct Coverage {
    channels: usize,
    bases: [usize; CHANNEL_LIMIT],
    widths: [usize; CHANNEL_LIMIT],
}

impl Coverage {
    pub(crate) fn of(pyramid: &Pyramid) -> Self {
        let channels = pyramid.channel_count();
        assert!(
            (1..=CHANNEL_LIMIT).contains(&channels),
            "a scene binds one to {CHANNEL_LIMIT} channels"
        );
        let mut bases = [0; CHANNEL_LIMIT];
        let mut widths = [0; CHANNEL_LIMIT];
        let mut base = 0;
        for (index, channel) in pyramid.channels().iter().enumerate() {
            let width = width_of(channel);
            bases[index] = base;
            widths[index] = width;
            base += width;
        }
        Self {
            channels,
            bases,
            widths,
        }
    }

    pub(crate) fn channels(self) -> usize {
        self.channels
    }

    pub(crate) fn entries(self) -> usize {
        self.bases[self.channels - 1] + self.widths[self.channels - 1]
    }

    pub(crate) fn base(self, channel: usize) -> usize {
        self.bases[channel]
    }

    pub(crate) fn width(self, channel: usize) -> usize {
        self.widths[channel]
    }
}

fn width_of(channel: &ChannelInfo) -> usize {
    match (channel.indexed(), channel.color_table()) {
        (false, _) => RAMP_ENTRIES,
        (true, Some(table)) => table.colors().len(),
        (true, None) => 1,
    }
}

pub(crate) fn bytes(labels: usize, palette: usize) -> u64 {
    let stride = (size_of::<FrameData>() as u64).next_multiple_of(256);
    let frames = stride;
    let neutral = size_of::<NeutralData>() as u64;
    let rows = (CHANNEL_LIMIT * size_of::<ChannelData>()) as u64;
    let palette = palette as u64 * size_of::<[f32; 4]>() as u64;
    let labels = labels_bytes(labels) as u64;
    let spans = (CHANNEL_LIMIT * 2 * size_of::<u32>()) as u64;
    frames + neutral + rows + palette + labels + spans
}

pub(crate) fn labels_bytes(capacity: usize) -> usize {
    capacity * 3 * size_of::<u32>()
}

pub(crate) struct SceneTable {
    frame: Buffer,
    neutral: Buffer,
    channels: Table<ChannelData>,
    palette: Table<[f32; 4]>,
    labels: Table<u32>,
    label_spans: Table<u32>,
    layout: BindGroupLayout,
    palettes: Vec<Option<PaletteCache>>,
    thresholds: Vec<Option<f32>>,
    written_channels: Vec<Option<ChannelData>>,
    written_labels: Vec<Option<(u32, Vec<u32>)>>,
    written_spans: Vec<u32>,
    coverage: Coverage,
    packs: [u32; 4],
    pack_channels: [[u32; 4]; PACK_LIMIT],
    group: BindGroup,
}

struct PaletteCache {
    transfer: TransferFunction,
    gamma: f32,
    equalized: bool,
    window: Intensity,
    histogram: Option<u64>,
    entries: Vec<[f32; 4]>,
    zone: (f32, f32),
}

impl SceneTable {
    pub(crate) fn new(
        device: &Device,
        layouts: &Layouts,
        coverage: Coverage,
        labels: usize,
        palette: usize,
    ) -> Self {
        let channels = coverage.channels();
        assert!(labels > 0, "a scene reserves at least one label row");
        assert!(
            palette >= coverage.entries(),
            "a scene reserves every entry of its palette"
        );
        assert!(
            palette as u64 * size_of::<[f32; 4]>() as u64
                <= device.limits().max_storage_buffer_binding_size,
            "the palette of this dataset needs {} bytes and the graphics device binds at most {}",
            palette * size_of::<[f32; 4]>(),
            device.limits().max_storage_buffer_binding_size
        );
        let stride = (size_of::<FrameData>() as u64).next_multiple_of(256);
        let frame = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("grana.frame.uniforms"),
            size: stride,
            usage: BufferUsages::UNIFORM | BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let neutral = NeutralData {
            words: [0; NEUTRAL_WORDS],
        };
        let neutral = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("grana.neutral.uniforms"),
            contents: bytemuck::bytes_of(&neutral),
            usage: BufferUsages::UNIFORM,
        });
        let table = Table::with_capacity(device, "grana.channels", CHANNEL_LIMIT);
        let palette_table = Table::with_capacity(device, "grana.palette", palette.max(1));
        let labels_table = Table::with_capacity(device, "grana.labels", labels * 3);
        let spans_table = Table::with_capacity(device, "grana.label.spans", CHANNEL_LIMIT * 2);
        let binding = SceneBinding {
            frame: wgpu::BufferBinding {
                buffer: &frame,
                offset: 0,
                size: wgpu::BufferSize::new(size_of::<FrameData>() as u64),
            },
            neutral: neutral.as_entire_binding(),
            channels: table.buffer().as_entire_binding(),
            palette: palette_table.buffer().as_entire_binding(),
            labels: labels_table.buffer().as_entire_binding(),
            label_spans: spans_table.buffer().as_entire_binding(),
        };
        let group = scene_group(device, &layouts.scene, &binding);
        Self {
            frame,
            neutral,
            channels: table,
            palette: palette_table,
            labels: labels_table,
            label_spans: spans_table,
            layout: layouts.scene.clone(),
            palettes: (0..channels).map(|_| None).collect(),
            thresholds: vec![None; channels],
            written_channels: vec![None; channels],
            written_labels: vec![None; channels],
            written_spans: Vec::new(),
            coverage,
            packs: [0; 4],
            pack_channels: [[u32::MAX; 4]; PACK_LIMIT],
            group,
        }
    }

    pub(crate) fn group(&self) -> &BindGroup {
        &self.group
    }

    pub(crate) fn bytes(&self) -> u64 {
        let stride = (size_of::<FrameData>() as u64).next_multiple_of(256);
        stride
            + self.neutral.size()
            + self.channels.bytes()
            + self.palette.bytes()
            + self.labels.bytes()
            + self.label_spans.bytes()
    }

    pub(crate) fn publish(
        &mut self,
        device: &Device,
        transfer: &mut grana_gpu::Transfer,
        encoder: &mut CommandEncoder,
        pyramid: &Pyramid,
        rows: &[ChannelRow],
    ) {
        assert_eq!(
            rows.len(),
            self.coverage.channels(),
            "the scene carries one row per channel"
        );
        let mut stale: Vec<usize> = Vec::new();
        for (index, row) in rows.iter().enumerate() {
            if self.build_palette(index, row) {
                stale.push(index);
            }
        }
        let data = channel_data(
            rows,
            &self.thresholds,
            &self.palettes,
            pyramid,
            self.coverage,
        );
        for (index, row) in data.rows.iter().enumerate() {
            if self.written_channels[index]
                .is_none_or(|written| bytemuck::bytes_of(&written) != bytemuck::bytes_of(row))
            {
                self.channels.write_at(transfer, encoder, index, &[*row]);
                self.written_channels[index] = Some(*row);
            }
        }
        for index in stale {
            let cache = self.palettes[index]
                .as_ref()
                .expect("a published row holds a built palette");
            self.palette
                .write_at(transfer, encoder, self.coverage.base(index), &cache.entries);
        }
        let mut spans = vec![0u32; CHANNEL_LIMIT * 2];
        let mut entries = Vec::with_capacity(rows.len());
        let mut total = 0usize;
        for (index, row) in rows.iter().enumerate() {
            let start = total;
            let mut words = Vec::new();
            if let Some(labels) = row.labels.as_ref() {
                for (label, label_row) in labels.overrides() {
                    words.push(*label);
                    words.push(label_row.alpha().to_bits());
                    words.push(u32::from(label_row.selected()));
                }
                total += words.len() / 3;
            }
            spans[index * 2] = start as u32;
            spans[index * 2 + 1] = (total - start) as u32;
            entries.push(words);
        }
        if self.labels.capacity() < total * 3 {
            self.labels.reserve(device, total * 3);
            self.rebuild(device);
        }
        if spans != self.written_spans {
            self.label_spans.write_at(transfer, encoder, 0, &spans);
            self.written_spans = spans;
        }
        let mut base = 0u32;
        for (index, words) in entries.into_iter().enumerate() {
            let count = (words.len() / 3) as u32;
            let unchanged = self.written_labels[index]
                .as_ref()
                .is_some_and(|(written_base, written)| *written_base == base && written == &words);
            if !unchanged {
                if !words.is_empty() {
                    self.labels
                        .write_at(transfer, encoder, base as usize * 3, &words);
                }
                self.written_labels[index] = Some((base, words));
            }
            base += count;
        }
        self.packs = data.packs;
        self.pack_channels = data.pack_channels;
    }

    fn rebuild(&mut self, device: &Device) {
        let group = {
            let binding = SceneBinding {
                frame: wgpu::BufferBinding {
                    buffer: &self.frame,
                    offset: 0,
                    size: wgpu::BufferSize::new(size_of::<FrameData>() as u64),
                },
                neutral: self.neutral.as_entire_binding(),
                channels: self.channels.buffer().as_entire_binding(),
                palette: self.palette.buffer().as_entire_binding(),
                labels: self.labels.buffer().as_entire_binding(),
                label_spans: self.label_spans.buffer().as_entire_binding(),
            };
            scene_group(device, &self.layout, &binding)
        };
        self.group = group;
    }

    pub(crate) fn packs(&self) -> [u32; 4] {
        self.packs
    }

    pub(crate) fn pack_channels(&self) -> [[u32; 4]; PACK_LIMIT] {
        self.pack_channels
    }

    pub(crate) fn write_frame(
        &self,
        transfer: &mut grana_gpu::Transfer,
        encoder: &mut CommandEncoder,
        frame: FrameData,
    ) {
        transfer.buffer(encoder, &self.frame, 0, bytemuck::bytes_of(&frame));
    }

    fn build_palette(&mut self, index: usize, row: &ChannelRow) -> bool {
        let width = self.coverage.width(index);
        let histogram = row.histogram.as_ref().map(|histogram| histogram.digest());
        let stale = match &self.palettes[index] {
            Some(cache) => {
                cache.transfer != row.transfer
                    || cache.gamma != row.gamma
                    || cache.equalized != row.equalized
                    || cache.window != row.intensity
                    || cache.histogram != histogram
            }
            None => true,
        };
        if !stale {
            return false;
        }
        if row.transfer.is_identity() {
            self.thresholds[index] = Some(0.0);
            self.palettes[index] = Some(PaletteCache {
                transfer: row.transfer.clone(),
                gamma: row.gamma,
                equalized: row.equalized,
                window: row.intensity,
                histogram,
                entries: vec![[0.0, 0.0, 0.0, 0.0]],
                zone: (0.0, 0.0),
            });
            return true;
        }
        assert!(
            row.transfer.table_len().is_none_or(|len| len <= width),
            "an indexed transfer function of a channel holds at most {width} colours, the width of its palette row"
        );
        let plain = row.labels.is_none();
        let curve = DisplayCurve::new(
            row.intensity,
            if plain { row.gamma } else { 1.0 },
            plain && row.equalized,
            row.histogram.as_deref(),
        );
        let lut = row.transfer.lut_mapped(width, &curve);
        self.thresholds[index] = lut
            .iter()
            .position(|stop| stop[3] > MINIMUM_ALPHA)
            .map(|position| position as f32 / width as f32);
        self.palettes[index] = Some(PaletteCache {
            transfer: row.transfer.clone(),
            gamma: row.gamma,
            equalized: row.equalized,
            window: row.intensity,
            histogram,
            entries: palette_entries(&lut),
            zone: zero_zone(&lut),
        });
        true
    }
}

fn zero_zone(lut: &[[f32; 4]]) -> (f32, f32) {
    let mut best = (0usize, 0usize);
    let mut run: Option<usize> = None;
    for (index, stop) in lut.iter().enumerate() {
        if stop[3] <= MINIMUM_ALPHA {
            let start = run.get_or_insert(index);
            if index + 1 - *start > best.1 - best.0 {
                best = (*start, index + 1);
            }
        } else {
            run = None;
        }
    }
    (best.0 as f32, best.1 as f32)
}

struct SceneBinding<'a> {
    frame: wgpu::BufferBinding<'a>,
    neutral: wgpu::BindingResource<'a>,
    channels: wgpu::BindingResource<'a>,
    palette: wgpu::BindingResource<'a>,
    labels: wgpu::BindingResource<'a>,
    label_spans: wgpu::BindingResource<'a>,
}

fn scene_group(device: &Device, layout: &BindGroupLayout, binding: &SceneBinding<'_>) -> BindGroup {
    device.create_bind_group(&BindGroupDescriptor {
        label: Some("grana.scene.group"),
        layout,
        entries: &[
            BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::Buffer(binding.frame.clone()),
            },
            BindGroupEntry {
                binding: 1,
                resource: binding.neutral.clone(),
            },
            BindGroupEntry {
                binding: 2,
                resource: binding.channels.clone(),
            },
            BindGroupEntry {
                binding: 4,
                resource: binding.palette.clone(),
            },
            BindGroupEntry {
                binding: 6,
                resource: binding.labels.clone(),
            },
            BindGroupEntry {
                binding: 7,
                resource: binding.label_spans.clone(),
            },
        ],
    })
}

fn palette_entries(lut: &[[f32; 4]]) -> Vec<[f32; 4]> {
    lut.iter()
        .map(|[red, green, blue, alpha]| {
            let opacity = alpha.clamp(0.0, TRANSPARENT_ALPHA);
            [*red, *green, *blue, -(1.0 - opacity).ln()]
        })
        .collect()
}

struct ChannelTable {
    rows: Vec<ChannelData>,
    packs: [u32; 4],
    pack_channels: [[u32; 4]; PACK_LIMIT],
}

fn channel_data(
    rows: &[ChannelRow],
    thresholds: &[Option<f32>],
    palettes: &[Option<PaletteCache>],
    pyramid: &Pyramid,
    coverage: Coverage,
) -> ChannelTable {
    let mut channels = 0u32;
    let mut categorical_mask = 0u32;
    let mut shading_mask = 0u32;
    let rows = rows
        .iter()
        .enumerate()
        .map(|(index, row)| {
            assert!(
                (0.0..=1.0).contains(&row.opacity),
                "a channel opacity lies in the unit interval"
            );
            let info = &pyramid.channels()[index];
            let range = info.intensity();
            let (start, inverse) = window(range, row.intensity);
            let opaque = thresholds[index];
            let categorical = if info.indexed() { 1.0 } else { 0.0 };
            let visible =
                opaque.map_or(f32::INFINITY, |position| unit_at(start, inverse, position));
            let threshold = match opaque {
                Some(position) if position <= 0.0 => f32::NEG_INFINITY,
                Some(_) => visible,
                None => f32::INFINITY,
            };
            let opacity = if row.visible { row.opacity } else { 0.0 };
            if opacity > 0.0 {
                channels |= 1 << index;
                if info.indexed() {
                    categorical_mask |= 1 << index;
                }
                if row.projection == grana_volume::Projection::Shading {
                    shading_mask |= 1 << index;
                }
            }
            let noise = info.statistics().noise();
            let (zone_start, zone_end) = palettes[index]
                .as_ref()
                .map_or((0.0, 0.0), |cache| cache.zone);
            ChannelData {
                opacity,
                start,
                inverse,
                threshold,
                projection: row.projection.code(),
                categorical,
                label_identity: f32::from(u8::from(row.transfer.is_identity())),
                palette_base: coverage.base(index) as f32,
                palette_width: coverage.width(index) as f32,
                noise_value: noise.value(),
                noise_gradient: noise.gradient(),
                zone_start,
                zone_end,
            }
        })
        .collect();
    let layout = PackLayout::of(pyramid.channels());
    let mut packs = 0u32;
    let mut pack_channels = [[u32::MAX; 4]; PACK_LIMIT];
    for (pack, spec) in layout.packs().iter().enumerate() {
        if spec
            .channels()
            .iter()
            .any(|channel| (channels >> channel) & 1 == 1)
        {
            packs |= 1 << pack;
        }
        for (component, channel) in spec.channels().iter().enumerate() {
            pack_channels[pack][component] = *channel as u32;
        }
    }
    ChannelTable {
        rows,
        packs: [channels, packs, categorical_mask, shading_mask],
        pack_channels,
    }
}

fn unit_at(start: f32, inverse: f32, position: f32) -> f32 {
    if inverse > 0.0 {
        start + position / inverse
    } else {
        f32::INFINITY
    }
}

fn window(range: Intensity, window: Intensity) -> (f32, f32) {
    let span = range.span();
    if span <= 0.0 {
        return (1.0, 0.0);
    }
    let start = (window.min() - range.min()) / span;
    let window_span = (window.max() - window.min()) / span;
    let inverse = if window_span > 0.0 {
        1.0 / window_span
    } else {
        0.0
    };
    (start, inverse)
}
