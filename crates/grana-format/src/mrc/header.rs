use std::path::Path;

pub(crate) const HEADER_LEN: usize = 1024;
const IMOD_STAMP: i32 = 1_146_047_817;

pub const EXTENSIONS: [&str; 9] = [
    "mrc", "mrcs", "map", "ccp4", "rec", "st", "ali", "preali", "mrcz",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Mode {
    Int8,
    Int16,
    Float32,
    ComplexInt16,
    ComplexFloat32,
    Uint16,
    Float16,
    Rgb8,
    Packed4Bit,
}

impl Mode {
    fn from_code(code: i32) -> Option<Self> {
        Some(match code {
            0 => Self::Int8,
            1 => Self::Int16,
            2 => Self::Float32,
            3 => Self::ComplexInt16,
            4 => Self::ComplexFloat32,
            6 => Self::Uint16,
            12 => Self::Float16,
            16 => Self::Rgb8,
            101 => Self::Packed4Bit,
            _ => return None,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Layout {
    ImageStack,
    Volume,
    VolumeStack,
}

#[derive(Clone, Debug)]
pub(crate) struct Header {
    pub(crate) nx: u32,
    pub(crate) ny: u32,
    pub(crate) nz: u32,
    pub(crate) mode: Mode,
    pub(crate) mode_code: i32,
    big_endian: bool,
    unsigned_bytes: bool,
    nsymbt: u32,
    layout: Layout,
    cell_a: [f32; 3],
    grid: [i32; 3],
    axis_map: [usize; 3],
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Endian {
    Little,
    Big,
}

impl Endian {
    fn i32(self, bytes: &[u8], at: usize) -> i32 {
        let part = bytes[at..at + 4]
            .try_into()
            .expect("four bytes read as i32");
        match self {
            Self::Little => i32::from_le_bytes(part),
            Self::Big => i32::from_be_bytes(part),
        }
    }

    fn f32(self, bytes: &[u8], at: usize) -> f32 {
        let part = bytes[at..at + 4]
            .try_into()
            .expect("four bytes read as f32");
        match self {
            Self::Little => f32::from_le_bytes(part),
            Self::Big => f32::from_be_bytes(part),
        }
    }

    fn opposite(self) -> Self {
        match self {
            Self::Little => Self::Big,
            Self::Big => Self::Little,
        }
    }
}

fn plausible(bytes: &[u8], endian: Endian) -> bool {
    if bytes.len() < HEADER_LEN {
        return false;
    }
    let mode = Mode::from_code(endian.i32(bytes, 12));
    let dims = [0usize, 4, 8].map(|at| endian.i32(bytes, at));
    mode.is_some() && dims.iter().all(|dim| (1..=(1 << 24)).contains(dim))
}

fn stamp_order(stamp: [u8; 4]) -> Option<Endian> {
    match (stamp[0], stamp[1]) {
        (0x44, 0x44 | 0x41) => Some(Endian::Little),
        (0x11, 0x11) => Some(Endian::Big),
        _ => None,
    }
}

fn endian_of(bytes: &[u8]) -> Endian {
    let stamp: [u8; 4] = bytes[212..216].try_into().expect("four stamp bytes");
    match stamp_order(stamp) {
        Some(endian) if plausible(bytes, endian) => endian,
        Some(endian) if plausible(bytes, endian.opposite()) => endian.opposite(),
        Some(endian) => endian,
        None => {
            if plausible(bytes, Endian::Little) || !plausible(bytes, Endian::Big) {
                Endian::Little
            } else {
                Endian::Big
            }
        }
    }
}

pub(crate) fn looks_like(bytes: &[u8]) -> bool {
    bytes.len() >= HEADER_LEN
        && !bytes.starts_with(&[0x1f, 0x8b])
        && (plausible(bytes, Endian::Little) || plausible(bytes, Endian::Big))
}

pub(crate) fn has_map_id(bytes: &[u8]) -> bool {
    bytes.get(208..211) == Some(b"MAP")
}

impl Header {
    pub(crate) fn parse(bytes: &[u8], path: &Path) -> Result<Self, crate::mrc::Error> {
        let fault =
            |detail: String| crate::error::Error::metadata(crate::error::Format::Mrc, path, detail);
        if bytes.len() < HEADER_LEN {
            return Err(fault(format!(
                "the file is {} bytes, shorter than the 1024-byte MRC header",
                bytes.len()
            )));
        }
        let endian = endian_of(bytes);
        let i = |at: usize| endian.i32(bytes, at);
        let mode_code = i(12);
        let Some(mode) = Mode::from_code(mode_code) else {
            return Err(crate::error::Error::unsupported(
                crate::error::Format::Mrc,
                path,
                format!("MODE {mode_code} is not an MRC2014 mode"),
            ));
        };
        let positive = |at: usize, name: &str| -> Result<u32, crate::mrc::Error> {
            let value = i(at);
            u32::try_from(value)
                .ok()
                .filter(|value| *value > 0)
                .ok_or_else(|| fault(format!("{name} is {value} and not positive")))
        };
        let nx = positive(0, "NX")?;
        let ny = positive(4, "NY")?;
        let nz = positive(8, "NZ")?;
        let nsymbt_raw = i(92);
        let nsymbt = u32::try_from(nsymbt_raw)
            .map_err(|_| fault(format!("NSYMBT is negative ({nsymbt_raw})")))?;
        let extension = path
            .extension()
            .and_then(|ext| ext.to_str())
            .map(str::to_ascii_lowercase)
            .unwrap_or_default();
        let ispg = i(88);
        let mz = i(36);
        let layout =
            if (401..=630).contains(&ispg) && mz > 0 && i32::try_from(nz).unwrap_or(-1) % mz == 0 {
                Layout::VolumeStack
            } else if ispg == 0 && !matches!(extension.as_str(), "map" | "rec" | "ccp4") {
                Layout::ImageStack
            } else {
                Layout::Volume
            };
        let map = [i(64), i(68), i(72)];
        let axis_map = permutation(map).ok_or_else(|| {
            fault(format!(
                "MAPC/MAPR/MAPS are not a permutation of 1, 2, 3 ({map:?})"
            ))
        })?;
        let imod_stamp = i(152) == IMOD_STAMP;
        let imod_flags = i(156);
        Ok(Self {
            nx,
            ny,
            nz,
            mode,
            mode_code,
            big_endian: endian == Endian::Big,
            unsigned_bytes: mode == Mode::Int8 && imod_stamp && imod_flags & 1 == 0,
            nsymbt,
            layout,
            cell_a: [
                endian.f32(bytes, 40),
                endian.f32(bytes, 44),
                endian.f32(bytes, 48),
            ],
            grid: [i(28), i(32), i(36)],
            axis_map,
        })
    }

    pub(crate) fn big_endian(&self) -> bool {
        self.big_endian
    }

    pub(crate) fn unsigned_bytes(&self) -> bool {
        self.unsigned_bytes
    }

    pub(crate) fn layout(&self) -> Layout {
        self.layout
    }

    pub(crate) fn data_offset(&self) -> u64 {
        HEADER_LEN as u64 + u64::from(self.nsymbt)
    }

    pub(crate) fn sizes(&self) -> (u32, u32) {
        match self.layout {
            Layout::ImageStack => (1, self.nz),
            Layout::Volume => (self.nz, 1),
            Layout::VolumeStack => {
                let mz = self.grid[2].max(1) as u32;
                (mz, self.nz / mz)
            }
        }
    }

    fn cell_step_angstrom(&self, axis: usize) -> Option<f64> {
        let cells = self.grid[axis];
        let length = f64::from(self.cell_a[axis]);
        (cells > 0 && length.is_finite() && length > 0.0).then(|| length / f64::from(cells))
    }

    pub(crate) fn steps_micrometres(&self) -> [Option<f32>; 3] {
        self.axis_map.map(|axis| {
            self.cell_step_angstrom(axis)
                .map(|angstrom| (angstrom / 1e4) as f32)
        })
    }
}

fn permutation(map: [i32; 3]) -> Option<[usize; 3]> {
    let mut seen = [false; 3];
    let mut out = [0usize; 3];
    for (index, value) in map.iter().enumerate() {
        let axis = usize::try_from(*value).ok()?.checked_sub(1)?;
        if axis > 2 || seen[axis] {
            return None;
        }
        seen[axis] = true;
        out[index] = axis;
    }
    Some(out)
}
