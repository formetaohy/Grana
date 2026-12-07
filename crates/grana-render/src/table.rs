use bytemuck::cast_slice;
use grana_gpu::Table;
use grana_volume::{CHANNEL_LIMIT, ChannelInfo, Intensity, PACK, PACK_LIMIT, Pyramid};
use wgpu::{
    BindGroup, BindGroupDescriptor, BindGroupEntry, Buffer, BufferUsages, Device, Queue,
    util::DeviceExt,
};

use crate::frame::FrameData;
use crate::label::Labels;
use crate::layout::Layouts;
use crate::schema::ChannelRow;
use crate::upload::Upload;
use grana_volume::TransferFunction;

const RAMP_ENTRIES: usize = 1024;

const TRANSPARENT_ALPHA: f32 = 0.999;

const MINIMUM_ALPHA: f32 = 1.0e-4;

const NEUTRAL_WORDS: usize = 108;

#[repr(C)]
#[derive(Clone, Copy, Debug, bytemuck::Pod, bytemuck::Zeroable)]
struct ChannelData {
    opacity: f32,
    start: f32,
    inverse: f32,
    threshold: f32,
    record: f32,
    value_min: f32,
    value_span: f32,
    label_base: f32,
    label_span: f32,
    palette_base: f32,
    palette_width: f32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, bytemuck::Pod, bytemuck::Zeroable)]
struct NeutralData {
    words: [u32; NEUTRAL_WORDS],
}

const _: () = {
    assert!(size_of::<ChannelData>() == 44);
    assert!(size_of::<NeutralData>() == 432);
};

#[derive(Clone, Copy, Debug)]
pub struct Coverage {
    channels: usize,
    bases: [usize; CHANNEL_LIMIT],
    widths: [usize; CHANNEL_LIMIT],
}

impl Coverage {
    pub fn of(pyramid: &Pyramid) -> Self {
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

    pub fn channels(self) -> usize {
        self.channels
    }

    pub fn entries(self) -> usize {
        self.bases[self.channels - 1] + self.widths[self.channels - 1]
    }

    pub fn base(self, channel: usize) -> usize {
        self.bases[channel]
    }

    pub fn width(self, channel: usize) -> usize {
        self.widths[channel]
    }
}

fn width_of(channel: &ChannelInfo) -> usize {
    channel
        .labels()
        .map_or(RAMP_ENTRIES, |labels| labels as usize + 1)
}

pub(crate) fn bytes(labels: usize, palette: usize) -> u64 {
    let frames = size_of::<FrameData>() as u64;
    let neutral = size_of::<NeutralData>() as u64;
    let rows = (CHANNEL_LIMIT * size_of::<ChannelData>()) as u64;
    let palette = palette as u64 * size_of::<[f32; 4]>() as u64;
    let labels = labels_bytes(labels) as u64;
    frames + neutral + rows + palette + labels
}

pub(crate) fn labels_bytes(capacity: usize) -> usize {
    capacity * size_of::<[f32; 2]>()
}

pub(crate) struct SceneTable {
    frame: Buffer,
    channels: Table<ChannelData>,
    palette: Table<[f32; 4]>,
    labels: Table<[f32; 2]>,
    transforms: Vec<Option<TransferFunction>>,
    thresholds: Vec<Option<f32>>,
    coverage: Coverage,
    floor: f32,
    packs: [u32; 4],
    label_lanes: u32,
    group: BindGroup,
    labels_capacity: usize,
}

impl SceneTable {
    pub fn new(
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
        let frame = uniform_buffer(device, "grana.frame.uniforms", size_of::<FrameData>());
        let neutral = NeutralData {
            words: [0; NEUTRAL_WORDS],
        };
        let neutral = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("grana.neutral.uniforms"),
            contents: bytemuck::bytes_of(&neutral),
            usage: BufferUsages::UNIFORM,
        });
        let table = Table::with_capacity(device, "grana.channels", CHANNEL_LIMIT);
        let palette_table = Table::with_capacity(device, "grana.palette", palette);
        let labels_table = Table::with_capacity(device, "grana.labels", labels);
        let binding = SceneBinding {
            frame: &frame,
            neutral: &neutral,
            channels: table.buffer(),
            palette: palette_table.buffer(),
            labels: labels_table.buffer(),
        };
        let group = scene_group(device, layouts, &binding);
        Self {
            frame,
            channels: table,
            palette: palette_table,
            labels: labels_table,
            transforms: vec![None; channels],
            thresholds: vec![None; channels],
            coverage,
            floor: 0.0,
            packs: [0; 4],
            label_lanes: 0,
            group,
            labels_capacity: labels,
        }
    }

    pub fn group(&self) -> &BindGroup {
        &self.group
    }

    pub fn bytes(&self) -> u64 {
        bytes(self.labels_capacity, self.coverage.entries())
    }

    pub fn publish(
        &mut self,
        device: &Device,
        queue: &Queue,
        upload: &mut Upload,
        pyramid: &Pyramid,
        rows: &[ChannelRow],
    ) {
        assert_eq!(
            rows.len(),
            self.coverage.channels(),
            "the scene carries one row per channel"
        );
        for (index, row) in rows.iter().enumerate() {
            if self.transforms[index].as_ref() != Some(&row.transfer) {
                self.write_transfer(upload, index, &row.transfer);
                self.transforms[index] = Some(row.transfer.clone());
            }
        }
        let data = channel_data(rows, &self.thresholds, pyramid, self.coverage);
        self.channels.write(device, queue, &data.rows);
        let palette = palette_data(rows, self.coverage);
        self.palette.write(device, queue, &palette);
        let labels = label_data(rows);
        assert!(
            labels.len() <= self.labels_capacity,
            "the label table holds every label of the scene"
        );
        self.labels.write(device, queue, &labels);
        self.floor = data.floor;
        self.packs = data.packs;
        self.label_lanes = data.label_lanes;
    }

    pub fn threshold_floor(&self) -> f32 {
        self.floor
    }

    pub fn packs(&self) -> [u32; 4] {
        self.packs
    }

    pub fn label_lanes(&self) -> u32 {
        self.label_lanes
    }

    pub fn write_frame(&self, queue: &Queue, frame: FrameData) {
        queue.write_buffer(&self.frame, 0, bytemuck::bytes_of(&frame));
    }

    fn write_transfer(&mut self, upload: &mut Upload, row: usize, transfer: &TransferFunction) {
        let width = self.coverage.width(row);
        assert!(
            transfer.table_len().is_none_or(|len| len <= width),
            "an indexed transfer function of a channel holds at most {width} colours, the width of its palette row"
        );
        let lut = transfer.lut(width);
        let entries = palette_entries(&lut);
        upload.buffer(
            self.palette.buffer(),
            (self.coverage.base(row) * size_of::<[f32; 4]>()) as u64,
            cast_slice(&entries),
        );
        self.thresholds[row] = lut
            .iter()
            .position(|stop| stop[3] > MINIMUM_ALPHA)
            .map(|index| index as f32 / width as f32);
    }
}

struct SceneBinding<'a> {
    frame: &'a Buffer,
    neutral: &'a Buffer,
    channels: &'a Buffer,
    palette: &'a Buffer,
    labels: &'a Buffer,
}

fn scene_group(device: &Device, layouts: &Layouts, binding: &SceneBinding<'_>) -> BindGroup {
    device.create_bind_group(&BindGroupDescriptor {
        label: Some("grana.scene.group"),
        layout: &layouts.scene,
        entries: &[
            BindGroupEntry {
                binding: 0,
                resource: binding.frame.as_entire_binding(),
            },
            BindGroupEntry {
                binding: 1,
                resource: binding.neutral.as_entire_binding(),
            },
            BindGroupEntry {
                binding: 2,
                resource: binding.channels.as_entire_binding(),
            },
            BindGroupEntry {
                binding: 4,
                resource: binding.palette.as_entire_binding(),
            },
            BindGroupEntry {
                binding: 6,
                resource: binding.labels.as_entire_binding(),
            },
        ],
    })
}

fn uniform_buffer(device: &Device, label: &'static str, size: usize) -> Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some(label),
        size: size as u64,
        usage: BufferUsages::UNIFORM | BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

fn label_data(rows: &[ChannelRow]) -> Vec<[f32; 2]> {
    let mut table = Vec::new();
    for row in rows {
        let Some(labels) = row.labels.as_ref() else {
            continue;
        };
        for label in labels.rows() {
            table.push([label.alpha(), f32::from(u8::from(label.selected()))]);
        }
    }
    table
}

fn palette_entries(lut: &[[f32; 4]]) -> Vec<[f32; 4]> {
    lut.iter()
        .map(|[red, green, blue, alpha]| {
            let opacity = alpha.clamp(0.0, TRANSPARENT_ALPHA);
            [*red, *green, *blue, -(1.0 - opacity).ln()]
        })
        .collect()
}

fn palette_data(rows: &[ChannelRow], coverage: Coverage) -> Vec<[f32; 4]> {
    let mut table = vec![[0.0f32; 4]; coverage.entries()];
    for (index, row) in rows.iter().enumerate() {
        let base = coverage.base(index);
        for (offset, entry) in palette_entries(&row.transfer.lut(coverage.width(index)))
            .into_iter()
            .enumerate()
        {
            table[base + offset] = entry;
        }
    }
    table
}

struct ChannelTable {
    rows: Vec<ChannelData>,
    floor: f32,
    packs: [u32; 4],
    label_lanes: u32,
}

fn channel_data(
    rows: &[ChannelRow],
    thresholds: &[Option<f32>],
    pyramid: &Pyramid,
    coverage: Coverage,
) -> ChannelTable {
    let mut floor = f32::INFINITY;
    let mut channels = 0u32;
    let mut label_base = 0u32;
    let mut label_lanes = 0u32;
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
            let span = row.labels.as_ref().map_or(0, Labels::span);
            let base = label_base;
            label_base += span;
            let record = match row.labels.is_some() {
                true => {
                    let lane = label_lanes as f32;
                    label_lanes += 1;
                    lane
                }
                false => -1.0,
            };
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
                floor = floor.min(threshold);
            }
            ChannelData {
                opacity,
                start,
                inverse,
                threshold,
                record,
                value_min: range.min(),
                value_span: range.span(),
                label_base: base as f32,
                label_span: span as f32,
                palette_base: coverage.base(index) as f32,
                palette_width: coverage.width(index) as f32,
            }
        })
        .collect();
    let packs = (0..PACK_LIMIT).fold(0u32, |mask, pack| {
        let members = (0..PACK).fold(0u32, |bits, component| {
            bits | ((channels >> (pack * PACK + component)) & 1)
        });
        mask | (u32::from(members != 0) << pack)
    });
    ChannelTable {
        rows,
        floor,
        packs: [channels, packs, 0, 0],
        label_lanes,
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
