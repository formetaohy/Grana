use std::path::Path;

use grana_volume::{Calibration, Illumination, Spacing, name_of, tint_of};

use crate::lif::Error;
use crate::lif::codec::{SampleFormat, sample_format};
use crate::lif::xml::{Axis, DimensionDesc, ImageNode};

const MAX_TILES: u32 = 1 << 20;

#[derive(Clone, Debug)]
pub(crate) struct Geometry {
    pub(crate) sx: u32,
    pub(crate) sy: u32,
    pub(crate) size_c: u32,
    pub(crate) size_z: u32,
    pub(crate) size_t: u32,
    pub(crate) lambda: u32,
    folded: Vec<(Axis, u64, u32)>,
    split: Vec<(Axis, u64, u32)>,
    pub(crate) split_count: u32,
    pub(crate) mosaic: u32,
    pub(crate) fmt: SampleFormat,
}

#[derive(Clone, Debug)]
pub(crate) struct ViewSpec {
    pub(crate) name: String,
    pub(crate) tint: [f32; 3],
    pub(crate) illumination: Option<Illumination>,
    pub(crate) channel: u32,
}

impl Geometry {
    pub(crate) fn of(node: &ImageNode, path: &Path) -> Result<Self, Error> {
        for dim in &node.dimensions {
            if matches!(dim.axis, Axis::X | Axis::Y | Axis::Z)
                && !dim.unit.is_empty()
                && !dim.unit.eq_ignore_ascii_case("m")
            {
                return Err(crate::error::Error::metadata(
                    crate::error::Format::Lif,
                    path,
                    format!(
                        "image '{}' declares its {} axis in `{}` instead of metres",
                        node.path,
                        dim.axis.name(),
                        dim.unit
                    ),
                ));
            }
        }
        let first = node.channels.first().ok_or_else(|| {
            crate::error::Error::metadata(
                crate::error::Format::Lif,
                path,
                format!("image '{}' has no channels", node.path),
            )
        })?;
        let fmt = sample_format(first, path)?;
        for channel in &node.channels[1..] {
            if sample_format(channel, path)? != fmt {
                return Err(crate::error::Error::unsupported(
                    crate::error::Format::Lif,
                    path,
                    format!(
                        "image '{}' stores its channels in different sample formats",
                        node.path
                    ),
                ));
            }
        }
        let lambda = node.count(Axis::Lambda);
        let size_c = u32::try_from(node.channels.len())
            .ok()
            .and_then(|count| count.checked_mul(lambda))
            .ok_or_else(|| {
                crate::error::Error::metadata(
                    crate::error::Format::Lif,
                    path,
                    "the channel count overflows",
                )
            })?;
        let mut folded = vec![(Axis::T, node.inc(Axis::T), node.count(Axis::T).max(1))];
        let mut split = Vec::new();
        for dim in &node.dimensions {
            match dim.axis {
                Axis::XtSlices | Axis::TSlices if dim.count > 1 => {
                    folded.push((dim.axis, dim.bytes_inc, dim.count));
                }
                Axis::Rotation | Axis::Other(_) if dim.count > 1 => {
                    split.push((dim.axis, dim.bytes_inc, dim.count));
                }
                _ => {}
            }
        }
        folded.sort_by_key(|(axis, _, _)| match axis {
            Axis::T => 0,
            Axis::XtSlices => 1,
            _ => 2,
        });
        let size_t = folded
            .iter()
            .try_fold(1u32, |acc, (_, _, count)| acc.checked_mul(*count))
            .ok_or_else(|| {
                crate::error::Error::metadata(
                    crate::error::Format::Lif,
                    path,
                    "the time count overflows",
                )
            })?;
        let split_count = split
            .iter()
            .try_fold(1u32, |acc, (_, _, count)| acc.checked_mul(*count))
            .ok_or_else(|| {
                crate::error::Error::metadata(
                    crate::error::Format::Lif,
                    path,
                    "the split-axis count overflows",
                )
            })?;
        let mosaic = node.count(Axis::Mosaic);
        if mosaic > MAX_TILES {
            return Err(crate::error::Error::metadata(
                crate::error::Format::Lif,
                path,
                format!("image '{}' declares {mosaic} mosaic tiles", node.path),
            ));
        }
        Ok(Self {
            sx: node.count(Axis::X),
            sy: node.count(Axis::Y),
            size_c,
            size_z: node.count(Axis::Z),
            size_t,
            lambda,
            folded,
            split,
            split_count,
            mosaic,
            fmt,
        })
    }

    pub(crate) fn plane_offset(
        &self,
        node: &ImageNode,
        channel: u32,
        z: u32,
        t: u32,
        split: u32,
        tile: u32,
    ) -> Option<u64> {
        let lambda = self.lambda.max(1);
        let desc = node.channels.get((channel / lambda) as usize)?;
        let step = channel % lambda;
        let mut offset = desc
            .bytes_inc
            .checked_add(u64::from(step).checked_mul(node.inc(Axis::Lambda))?)?
            .checked_add(u64::from(z).checked_mul(node.inc(Axis::Z))?)?
            .checked_add(u64::from(tile).checked_mul(node.inc(Axis::Mosaic))?)?;
        let mut rest = t;
        for (_, inc, count) in &self.folded {
            let index = rest % count;
            rest /= count;
            offset = offset.checked_add(u64::from(index).checked_mul(*inc)?)?;
        }
        let mut rest = split;
        for (_, inc, count) in &self.split {
            let index = rest % count;
            rest /= count;
            offset = offset.checked_add(u64::from(index).checked_mul(*inc)?)?;
        }
        Some(offset)
    }

    pub(crate) fn split_label(&self, split: u32) -> Option<String> {
        if self.split.is_empty() {
            return None;
        }
        let mut rest = split;
        let mut parts = Vec::new();
        for (axis, _, count) in &self.split {
            let index = rest % count;
            rest /= count;
            parts.push(format!("{} {index}", axis.name()));
        }
        Some(parts.join(", "))
    }
}

pub(crate) fn bytes_needed(node: &ImageNode, bytes_per_sample: u64) -> u64 {
    let mut need: u64 = 0;
    for dim in &node.dimensions {
        need = need
            .saturating_add(u64::from(dim.count.saturating_sub(1)).saturating_mul(dim.bytes_inc));
    }
    need.saturating_add(
        node.channels
            .iter()
            .map(|channel| channel.bytes_inc)
            .max()
            .unwrap_or(0),
    )
    .saturating_add(bytes_per_sample)
}

pub(crate) fn views(node: &ImageNode, geometry: &Geometry) -> Vec<ViewSpec> {
    let lambda_dim = node.dim(Axis::Lambda).filter(|dim| dim.count > 1);
    let lambda = geometry.lambda.max(1);
    (0..geometry.size_c)
        .map(|channel| {
            let ci = (channel / lambda) as usize;
            let step = channel % lambda;
            let desc = &node.channels[ci];
            let base = desc
                .dye_name
                .clone()
                .or_else(|| (!desc.lut_name.is_empty()).then(|| desc.lut_name.clone()));
            let named = match lambda_dim {
                Some(dim) => {
                    let value = dim.coordinate(step);
                    let nm = if dim.unit.eq_ignore_ascii_case("m") {
                        value * 1e9
                    } else {
                        value
                    };
                    Some(format!(
                        "{} {:.0} nm",
                        base.clone().unwrap_or_else(|| format!("Ch{ci}")),
                        nm
                    ))
                }
                None => base,
            };
            let name = named
                .filter(|name| !name.trim().is_empty())
                .or_else(|| desc.dye_name.clone().filter(|name| !name.trim().is_empty()))
                .unwrap_or_else(|| name_of(channel));
            let tint = lut_color(&desc.lut_name)
                .and_then(color)
                .unwrap_or_else(|| tint_of(channel));
            let illumination = node
                .hardware
                .acquisition_mode
                .as_deref()
                .and_then(Illumination::of);
            ViewSpec {
                name,
                tint,
                illumination,
                channel,
            }
        })
        .collect()
}

fn lut_color(lut: &str) -> Option<&'static str> {
    match lut.to_ascii_lowercase().as_str() {
        "red" => Some("#FF0000"),
        "green" => Some("#00FF00"),
        "blue" => Some("#0000FF"),
        "cyan" => Some("#00FFFF"),
        "magenta" => Some("#FF00FF"),
        "yellow" => Some("#FFFF00"),
        "gray" | "grey" | "white" => Some("#FFFFFF"),
        _ => None,
    }
}

fn color(value: &str) -> Option<[f32; 3]> {
    let hex = value.strip_prefix('#')?;
    let bytes = hex.as_bytes();
    if bytes.len() != 6 {
        return None;
    }
    let component = |pair: &[u8]| {
        let text = std::str::from_utf8(pair).ok()?;
        u8::from_str_radix(text, 16)
            .ok()
            .map(|value| f32::from(value) / 255.0)
    };
    Some([
        component(&bytes[0..2])?,
        component(&bytes[2..4])?,
        component(&bytes[4..6])?,
    ])
}

pub(crate) fn round_noise(value: f64) -> f64 {
    if !value.is_finite() || value == 0.0 {
        return value;
    }
    format!("{value:.14e}").parse().unwrap_or(value)
}

fn positive(value: Option<f64>) -> Option<f32> {
    value
        .map(|value| value as f32)
        .filter(|value| value.is_finite() && *value > 0.0)
}

fn um_step(dim: Option<&DimensionDesc>) -> Option<f64> {
    dim.filter(|dim| dim.unit.eq_ignore_ascii_case("m"))
        .and_then(DimensionDesc::step)
        .filter(|step| *step > 0.0 && *step < 1e-2)
        .map(|step| step * 1e6)
}

pub(crate) fn metre_step(dim: Option<&DimensionDesc>) -> Option<f64> {
    dim.filter(|dim| dim.unit.eq_ignore_ascii_case("m"))
        .and_then(DimensionDesc::step)
        .filter(|step| *step > 0.0)
}

pub(crate) fn spacing_of(node: &ImageNode, size_z: u32) -> (Spacing, Calibration) {
    let physical = (
        um_step(node.dim(Axis::X)).map(round_noise),
        um_step(node.dim(Axis::Y)).map(round_noise),
        um_step(node.dim(Axis::Z)).map(round_noise),
    );
    let Some(x) = positive(physical.0) else {
        return (Spacing::new(1.0, 1.0, 1.0), Calibration::Uncalibrated);
    };
    let y = positive(physical.1).unwrap_or(x);
    match positive(physical.2) {
        Some(z) => (Spacing::new(x, y, z), Calibration::Recorded),
        None if size_z > 1 => (Spacing::new(x, y, x), Calibration::Assumed),
        None => (Spacing::new(x, y, x), Calibration::Recorded),
    }
}

pub(crate) fn interval_of(node: &ImageNode) -> f32 {
    node.dim(Axis::T)
        .and_then(DimensionDesc::step)
        .map(round_noise)
        .and_then(|value| {
            let value = value as f32;
            (value.is_finite() && value > 0.0).then_some(value)
        })
        .unwrap_or(1.0)
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;
    use crate::lif::xml::ChannelDesc;

    fn channel(resolution_bits: u32) -> ChannelDesc {
        ChannelDesc {
            data_type: 0,
            resolution_bits,
            bytes_inc: 2,
            lut_name: String::new(),
            dye_name: None,
            channel_tag: 0,
        }
    }

    #[test]
    fn mixed_channel_formats_are_rejected() {
        let node = ImageNode {
            path: "mixed".to_string(),
            memory_block_id: String::new(),
            channels: vec![channel(8), channel(16)],
            dimensions: Vec::new(),
            hardware: crate::lif::xml::Hardware::default(),
            tile_scan: None,
            flim: None,
            external: None,
        };
        let error = Geometry::of(&node, Path::new("mixed.lif")).expect_err("mixed formats fail");
        assert!(
            error.to_string().contains("different sample formats"),
            "{error}"
        );
    }
}
