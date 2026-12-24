use grana_core::{ColorTable, VoxelData, VoxelFormat};

use crate::tiff::sample::{SampleFormat, SampleType};

const PHOTOMETRIC_WHITE_IS_ZERO: u16 = 0;
const PHOTOMETRIC_BLACK_IS_ZERO: u16 = 1;
const PHOTOMETRIC_RGB: u16 = 2;
const PHOTOMETRIC_PALETTE: u16 = 3;
const PHOTOMETRIC_MASK: u16 = 4;
const PHOTOMETRIC_CMYK: u16 = 5;
const PHOTOMETRIC_YCBCR: u16 = 6;
const PHOTOMETRIC_CIELAB: u16 = 8;
const PHOTOMETRIC_ICCLAB: u16 = 9;

const DEFAULT_COEFFICIENTS: [f64; 3] = [0.299, 0.587, 0.114];

const D50_WHITE: [f64; 3] = [0.9642, 1.0, 0.8249];
const D65_WHITE: [f64; 3] = [0.95047, 1.0, 1.08883];
const BRADFORD: [[f64; 3]; 3] = [
    [0.8951, 0.2664, -0.1614],
    [-0.7502, 1.7135, 0.0367],
    [0.0389, -0.0685, 1.0296],
];
const XYZ_TO_SRGB: [[f64; 3]; 3] = [
    [3.2404542, -1.5371385, -0.4985314],
    [-0.969266, 1.8760108, 0.041556],
    [0.0556434, -0.2040259, 1.0572252],
];

pub(crate) enum ColorModel {
    Gray {
        inverted: bool,
    },
    Rgb,
    Palette {
        color_map: ColorMap,
    },
    Mask,
    Cmyk,
    YCbCr {
        coefficients: [f64; 3],
        subsampling: [u32; 2],
    },
    Lab(Lab),
}

pub(crate) struct Lab {
    encoding: LabEncoding,
    lightness_only: bool,
    white: [f64; 3],
    matrix: [[f64; 3]; 3],
}

#[derive(Clone, Copy)]
pub(crate) enum LabEncoding {
    CieEight,
    CieSixteen,
    IccEight,
    IccSixteen,
}

impl LabEncoding {
    fn of(photometric: u16, sample: SampleType) -> Result<Self, String> {
        match (sample.format, sample.bits) {
            (SampleFormat::Float | SampleFormat::ComplexSigned | SampleFormat::ComplexFloat, _) => {
                Err("the TIFF Lab page carries non-integer samples".to_string())
            }
            (_, 8) if photometric == PHOTOMETRIC_CIELAB => Ok(Self::CieEight),
            (_, 16) if photometric == PHOTOMETRIC_CIELAB => Ok(Self::CieSixteen),
            (_, 8) if photometric == PHOTOMETRIC_ICCLAB => Ok(Self::IccEight),
            (_, 16) if photometric == PHOTOMETRIC_ICCLAB => Ok(Self::IccSixteen),
            (_, bits) => Err(format!("the TIFF Lab page carries {bits} bits per sample")),
        }
    }

    fn mask(self) -> i32 {
        match self {
            Self::CieEight | Self::IccEight => 0xff,
            Self::CieSixteen | Self::IccSixteen => 0xffff,
        }
    }

    fn lightness(self, code: u32) -> f64 {
        match self {
            Self::CieEight | Self::IccEight => f64::from(code) / 255.0 * 100.0,
            Self::CieSixteen => f64::from(code) / 65535.0 * 100.0,
            Self::IccSixteen => f64::from(code) / 65280.0 * 100.0,
        }
    }

    fn chroma(self, code: u32) -> f64 {
        match self {
            Self::CieEight => f64::from(code as u8 as i8),
            Self::CieSixteen => f64::from(code as u16 as i16) / 256.0,
            Self::IccEight => f64::from(code) - 128.0,
            Self::IccSixteen => f64::from(code) / 256.0 - 128.0,
        }
    }
}

impl Lab {
    fn of(
        photometric: u16,
        sample: SampleType,
        values: &ColorValues,
        lightness_only: bool,
    ) -> Result<Self, String> {
        let white = match values.white_point.as_deref() {
            None => D50_WHITE,
            Some(&[x, y]) => {
                if !x.is_finite() || !y.is_finite() || y <= 0.0 || x < 0.0 || x + y > 1.0 {
                    return Err("the TIFF WhitePoint tag is not a chromaticity".to_string());
                }
                [x / y, 1.0, (1.0 - x - y) / y]
            }
            Some(_) => {
                return Err("the TIFF WhitePoint tag holds one chromaticity".to_string());
            }
        };
        Ok(Self {
            encoding: LabEncoding::of(photometric, sample)?,
            lightness_only,
            white,
            matrix: adapted_matrix(white),
        })
    }

    fn to_srgb(&self, lab: [f64; 3]) -> [f32; 3] {
        let fy = (lab[0] + 16.0) / 116.0;
        let fx = fy + lab[1] / 500.0;
        let fz = fy - lab[2] / 200.0;
        let xyz = [
            self.white[0] * inverse(fx),
            inverse(fy),
            self.white[2] * inverse(fz),
        ];
        multiply(self.matrix, xyz).map(|channel| {
            let linear = channel.clamp(0.0, 1.0);
            let srgb = if linear <= 0.003_130_8 {
                12.92 * linear
            } else {
                1.055 * linear.powf(1.0 / 2.4) - 0.055
            };
            srgb.clamp(0.0, 1.0) as f32
        })
    }
}

fn adapted_matrix(white: [f64; 3]) -> [[f64; 3]; 3] {
    let source = multiply(BRADFORD, white);
    let dest = multiply(BRADFORD, D65_WHITE);
    let scale = [
        [dest[0] / source[0], 0.0, 0.0],
        [0.0, dest[1] / source[1], 0.0],
        [0.0, 0.0, dest[2] / source[2]],
    ];
    compose(
        XYZ_TO_SRGB,
        compose(invert(BRADFORD), compose(scale, BRADFORD)),
    )
}

fn multiply(matrix: [[f64; 3]; 3], vector: [f64; 3]) -> [f64; 3] {
    matrix.map(|row| row[0] * vector[0] + row[1] * vector[1] + row[2] * vector[2])
}

fn compose(left: [[f64; 3]; 3], right: [[f64; 3]; 3]) -> [[f64; 3]; 3] {
    let mut product = [[0.0; 3]; 3];
    for (row, target) in product.iter_mut().enumerate() {
        for (column, cell) in target.iter_mut().enumerate() {
            *cell = left[row][0] * right[0][column]
                + left[row][1] * right[1][column]
                + left[row][2] * right[2][column];
        }
    }
    product
}

fn invert(matrix: [[f64; 3]; 3]) -> [[f64; 3]; 3] {
    let [[a, b, c], [d, e, f], [g, h, i]] = matrix;
    let determinant = a * (e * i - f * h) - b * (d * i - f * g) + c * (d * h - e * g);
    assert!(determinant != 0.0, "the Bradford transform is invertible");
    [
        [
            (e * i - f * h) / determinant,
            (c * h - b * i) / determinant,
            (b * f - c * e) / determinant,
        ],
        [
            (f * g - d * i) / determinant,
            (a * i - c * g) / determinant,
            (c * d - a * f) / determinant,
        ],
        [
            (d * h - e * g) / determinant,
            (b * g - a * h) / determinant,
            (a * e - b * d) / determinant,
        ],
    ]
}

impl ColorModel {
    pub(crate) fn of(
        photometric: Option<u64>,
        samples: u32,
        sample: SampleType,
        values: &ColorValues,
        coded: bool,
    ) -> Result<Self, String> {
        let photometric = photometric.unwrap_or(u64::from(PHOTOMETRIC_WHITE_IS_ZERO));
        let photometric = u16::try_from(photometric)
            .map_err(|_| "the TIFF photometric interpretation is out of range".to_string())?;
        match photometric {
            PHOTOMETRIC_WHITE_IS_ZERO => {
                samples_with(samples, 1, &values.extra)?;
                Ok(Self::Gray { inverted: true })
            }
            PHOTOMETRIC_BLACK_IS_ZERO => {
                samples_with(samples, 1, &values.extra)?;
                Ok(Self::Gray { inverted: false })
            }
            PHOTOMETRIC_RGB => {
                samples_with(samples, 3, &values.extra)?;
                Ok(Self::Rgb)
            }
            PHOTOMETRIC_PALETTE => {
                samples_with(samples, 1, &values.extra)?;
                let Some(map) = values.color_map.as_deref() else {
                    return Err("the palette TIFF page carries no color map".to_string());
                };
                if sample.bits > 8 {
                    if sample.bits > 16 {
                        return Err(format!(
                            "the TIFF palette carries {} bits per sample, which exceeds the sixteen bits a color map holds",
                            sample.bits
                        ));
                    }
                    let count = 1usize << sample.bits;
                    if map.len() != count * 3 {
                        return Err(format!(
                            "the TIFF color map holds {} entries where {count} colors need {}",
                            map.len(),
                            count * 3
                        ));
                    }
                    return Ok(Self::Gray { inverted: false });
                }
                Ok(Self::Palette {
                    color_map: ColorMap::of(map, sample.bits)?,
                })
            }
            PHOTOMETRIC_MASK => {
                samples_with(samples, 1, &values.extra)?;
                Ok(Self::Mask)
            }
            PHOTOMETRIC_CMYK => {
                samples_with(samples, 4, &values.extra)?;
                Ok(Self::Cmyk)
            }
            PHOTOMETRIC_YCBCR => {
                let subsampling = values.subsampling.unwrap_or([2, 2]);
                if subsampling.contains(&0) {
                    return Err("the TIFF YCbCr subsampling is invalid".to_string());
                }
                if !coded && subsampling != [1, 1] && sample.bits != 8 {
                    return Err(format!(
                        "the TIFF YCbCr subsampling {}x{} stores {}-bit samples outside plain JPEG coding",
                        subsampling[0], subsampling[1], sample.bits
                    ));
                }
                samples_with(samples, 3, &values.extra)?;
                let coefficients = values
                    .coefficients
                    .as_deref()
                    .filter(|values| values.len() == 3)
                    .map(|values| [values[0], values[1], values[2]])
                    .unwrap_or(DEFAULT_COEFFICIENTS);
                Ok(Self::YCbCr {
                    coefficients,
                    subsampling,
                })
            }
            PHOTOMETRIC_CIELAB | PHOTOMETRIC_ICCLAB => {
                let lightness_only = samples == 1;
                if lightness_only {
                    samples_with(samples, 1, &values.extra)?;
                } else {
                    samples_with(samples, 3, &values.extra)?;
                }
                Ok(Self::Lab(Lab::of(
                    photometric,
                    sample,
                    values,
                    lightness_only,
                )?))
            }
            other => Err(format!(
                "the TIFF photometric interpretation {other} is not supported"
            )),
        }
    }

    pub(crate) fn channels(&self) -> u32 {
        match self {
            Self::Gray { .. } | Self::Palette { .. } | Self::Mask => 1,
            Self::Lab(lab) if lab.lightness_only => 1,
            Self::Rgb | Self::Cmyk | Self::YCbCr { .. } | Self::Lab(_) => 3,
        }
    }

    pub(crate) fn inverted(&self) -> bool {
        matches!(self, Self::Gray { inverted: true })
    }

    pub(crate) fn color_table(&self) -> Option<ColorTable> {
        match self {
            Self::Palette { color_map } => Some(color_map.color_table()),
            _ => None,
        }
    }

    pub(crate) fn label_color_table(&self) -> Option<ColorTable> {
        match self {
            Self::Palette { color_map } if color_map.monotonic_gray() => None,
            _ => self.color_table(),
        }
    }

    pub(crate) fn converts(&self) -> bool {
        matches!(self, Self::Cmyk | Self::YCbCr { .. } | Self::Lab(_))
    }

    pub(crate) fn subsampling(&self) -> Option<[u32; 2]> {
        match self {
            Self::YCbCr { subsampling, .. } if *subsampling != [1, 1] => Some(*subsampling),
            _ => None,
        }
    }

    pub(crate) fn subsampled_bytes(&self, width: usize, rows: usize) -> Option<usize> {
        let [horizontal, vertical] = self.subsampling()?;
        let groups = width
            .div_ceil(horizontal as usize)
            .checked_mul(rows.div_ceil(vertical as usize))?;
        let luma = width.checked_mul(rows)?;
        groups
            .checked_mul(2)
            .and_then(|chroma| chroma.checked_add(luma))
    }

    pub(crate) fn expand_subsampled(
        &self,
        data: &[u8],
        width: usize,
        rows: usize,
    ) -> Option<Vec<u8>> {
        let [horizontal, vertical] = self.subsampling()?;
        let (horizontal, vertical) = (horizontal as usize, vertical as usize);
        let mut expanded = Vec::with_capacity(width.checked_mul(rows)?.checked_mul(3)?);
        let mut at = 0usize;
        for group_y in (0..rows).step_by(vertical) {
            for group_x in (0..width).step_by(horizontal) {
                let block_w = horizontal.min(width - group_x);
                let block_h = vertical.min(rows - group_y);
                let luma = data.get(at..at + block_w * block_h)?;
                let chroma = data.get(at + block_w * block_h..at + block_w * block_h + 2)?;
                at += block_w * block_h + 2;
                for y in luma.chunks_exact(block_w) {
                    for value in y {
                        expanded.extend_from_slice(&[*value, chroma[0], chroma[1]]);
                    }
                }
            }
        }
        (at == data.len()).then_some(expanded)
    }

    pub(crate) fn convert(
        &self,
        format: VoxelFormat,
        maximum: f32,
        samples: usize,
        data: &VoxelData,
    ) -> VoxelData {
        let pixels = data.voxel_count() / samples;
        let channels = match self {
            Self::Lab(lab) if lab.lightness_only => 1,
            _ => 3,
        };
        let count = pixels * channels;
        let scale = f64::from(maximum);
        let mut index = 0;
        let mut cached: (usize, [f64; 3]) = (usize::MAX, [0.0; 3]);
        VoxelData::from_values(format, count, || {
            let pixel = index / channels;
            let channel = index % channels;
            index += 1;
            let base = pixel * samples;
            if cached.0 != pixel {
                cached = (pixel, self.pixel(samples, base, scale, maximum, data));
            }
            (cached.1[channel]).clamp(0.0, 1.0) * scale
        })
    }

    fn pixel(
        &self,
        samples: usize,
        base: usize,
        scale: f64,
        maximum: f32,
        data: &VoxelData,
    ) -> [f64; 3] {
        match self {
            Self::Cmyk => {
                let [cyan, magenta, yellow, black] =
                    [0, 1, 2, 3].map(|slot| f64::from(data.value(base + slot)) / scale);
                let paper = 1.0 - black;
                [
                    (1.0 - cyan) * paper,
                    (1.0 - magenta) * paper,
                    (1.0 - yellow) * paper,
                ]
            }
            Self::YCbCr { coefficients, .. } => {
                let [kr, kg, kb] = *coefficients;
                let y = f64::from(data.value(base)) / scale;
                let cb = (f64::from(data.value(base + 1)) - f64::from(maximum) * 0.5) / scale;
                let cr = (f64::from(data.value(base + 2)) - f64::from(maximum) * 0.5) / scale;
                [
                    y + 2.0 * (1.0 - kr) * cr,
                    y - 2.0 * (1.0 - kb) * kb / kg * cb - 2.0 * (1.0 - kr) * kr / kg * cr,
                    y + 2.0 * (1.0 - kb) * cb,
                ]
            }
            Self::Lab(lab) => {
                let mask = lab.encoding.mask();
                let code = |slot: usize| (data.value(base + slot) as i32 & mask) as u32;
                let values = if lab.lightness_only {
                    [lab.encoding.lightness(code(0)), 0.0, 0.0]
                } else {
                    [
                        lab.encoding.lightness(code(0)),
                        lab.encoding.chroma(code(1)),
                        lab.encoding.chroma(code(2)),
                    ]
                };
                lab.to_srgb(values).map(f64::from)
            }
            _ => [
                f64::from(data.value(base)) / scale,
                f64::from(data.value(base + 1.min(samples - 1))) / scale,
                f64::from(data.value(base + 2.min(samples - 1))) / scale,
            ],
        }
    }
}

pub(crate) struct ColorMap {
    entries: Vec<[f32; 3]>,
}

impl ColorMap {
    fn of(values: &[u64], bits: u16) -> Result<Self, String> {
        if bits == 0 || bits > 8 {
            return Err(format!(
                "the TIFF palette carries {bits} bits per sample, which exceeds the eight bits a color map holds"
            ));
        }
        let count = 1usize << bits;
        if values.len() != count * 3 {
            return Err(format!(
                "the TIFF color map holds {} entries where {count} colors need {}",
                values.len(),
                count * 3
            ));
        }
        let entries = (0..count)
            .map(|index| {
                [
                    values[index].min(u64::from(u16::MAX)) as u16,
                    values[count + index].min(u64::from(u16::MAX)) as u16,
                    values[2 * count + index].min(u64::from(u16::MAX)) as u16,
                ]
                .map(|component| f32::from(component) / 65535.0)
            })
            .collect();
        Ok(Self { entries })
    }

    fn color_table(&self) -> ColorTable {
        ColorTable::new(self.entries.clone())
    }

    fn monotonic_gray(&self) -> bool {
        self.entries
            .iter()
            .all(|entry| entry[0] == entry[1] && entry[1] == entry[2])
            && self.entries.windows(2).all(|pair| pair[1][0] >= pair[0][0])
    }
}

pub(crate) struct ColorValues {
    pub white_point: Option<Vec<f64>>,
    pub color_map: Option<Vec<u64>>,
    pub subsampling: Option<[u32; 2]>,
    pub coefficients: Option<Vec<f64>>,
    pub extra: Vec<u64>,
}

fn inverse(value: f64) -> f64 {
    const EPSILON: f64 = 216.0 / 24389.0;
    const KAPPA: f64 = 24389.0 / 27.0;
    let cube = value * value * value;
    if cube > EPSILON {
        cube
    } else {
        (116.0 * value - 16.0) / KAPPA
    }
}

fn samples_with(samples: u32, base: u32, extra: &[u64]) -> Result<(), String> {
    if samples < base {
        return Err(format!(
            "the TIFF page holds {samples} samples per pixel where its color space needs {base}"
        ));
    }
    let extras = samples - base;
    if extras != extra.len() as u32 && !(extra.is_empty() && extras == 1) {
        return Err(format!(
            "the TIFF page holds {extras} extra samples but declares {}",
            extra.len()
        ));
    }
    if extra.iter().any(|value| *value > 2) {
        return Err("the TIFF extra samples carry an unknown meaning".to_string());
    }
    Ok(())
}
