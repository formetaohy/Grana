use std::path::Path;

use grana_volume::Level;

use crate::readout::error::Error;

mod picasso;
mod text;
mod write;

pub use write::{Metadata, Table};

const BLOCK: usize = 1 << 16;
const FRAME_TOLERANCE: f64 = 1.0e-6;

#[derive(Clone, Copy)]
pub struct Localization {
    time: u32,
    center: [f32; 3],
    sigma: [f32; 3],
    quality: f32,
    group: Option<u32>,
}

impl Localization {
    pub fn time(&self) -> u32 {
        self.time
    }

    pub fn center(&self) -> [f32; 3] {
        self.center
    }

    pub fn sigma(&self) -> [f32; 3] {
        self.sigma
    }

    pub fn quality(&self) -> f32 {
        self.quality
    }

    pub fn group(&self) -> Option<u32> {
        self.group
    }
}

pub struct Frame<'a> {
    time: u32,
    rows: &'a [Localization],
}

impl<'a> Frame<'a> {
    pub fn time(&self) -> u32 {
        self.time
    }

    pub fn rows(&self) -> &'a [Localization] {
        self.rows
    }
}

pub struct Reader {
    pixel: f32,
    width: u32,
    height: u32,
    volume: bool,
    photons: bool,
    total: u64,
    rows: Vec<Localization>,
    start: usize,
}

enum Blocks {
    Picasso(picasso::Blocks),
    Text(text::Blocks),
}

impl Blocks {
    fn read(&mut self, out: &mut Vec<Row>) -> Result<usize, Error> {
        match self {
            Self::Picasso(blocks) => blocks.read(out),
            Self::Text(blocks) => blocks.read(out),
        }
    }
}

pub(super) struct Header {
    pub(super) rows: u64,
    pub(super) pixel: f32,
    pub(super) width: u32,
    pub(super) height: u32,
    pub(super) volume: bool,
    pub(super) photons: bool,
    pub(super) shift: Option<u32>,
}

#[derive(Clone, Copy)]
pub(super) struct Place {
    level: Level,
    shift: u32,
}

pub(super) struct Row {
    pub(super) time: u32,
    pub(super) center: [f32; 3],
    pub(super) sigma: [f32; 3],
    pub(super) quality: f32,
    pub(super) group: Option<u32>,
}

impl Place {
    fn row(&self, path: &Path, at: u64, row: Row) -> Result<Localization, Error> {
        if !row.center.iter().all(|value| value.is_finite()) {
            return Err(crate::error::Error::table(
                crate::error::Format::Readout,
                path,
                format!("the row {at} lies at an infinite center"),
            ));
        }
        if !row.quality.is_finite() {
            return Err(crate::error::Error::table(
                crate::error::Format::Readout,
                path,
                format!("the row {at} carries an infinite quality"),
            ));
        }
        if !row
            .sigma
            .iter()
            .all(|value| value.is_finite() && *value > 0.0)
        {
            return Err(crate::error::Error::table(
                crate::error::Format::Readout,
                path,
                format!("the row {at} carries a localization without a finite sigma"),
            ));
        }
        let Some(time) = row.time.checked_sub(self.shift) else {
            return Err(crate::error::Error::table(
                crate::error::Format::Readout,
                path,
                format!("the row {at} carries the frame {}", row.time),
            ));
        };
        let voxel = self.level.voxel();
        let index = [0, 1, 2].map(|axis| row.center[axis] / voxel[axis]);
        Ok(Localization {
            time,
            center: self.level.corner(index),
            sigma: row.sigma,
            quality: row.quality,
            group: row.group,
        })
    }
}

pub fn has_extension(path: &Path) -> bool {
    text::has_extension(path) || picasso::has_extension(path)
}

pub fn is_picasso(path: &Path) -> bool {
    picasso::has_extension(path)
}

pub fn open(
    path: &Path,
    level: Level,
    frames: u32,
    report: &mut dyn FnMut(u64, u64) -> bool,
) -> Result<Option<Reader>, Error> {
    assert!(frames > 0, "a localization table names a time series");
    let opened = if picasso::has_extension(path) {
        let (blocks, header) = picasso::open(path, level, frames)?;
        Some((Blocks::Picasso(blocks), header))
    } else {
        text::open(path, level, frames, report)?
            .map(|(blocks, header)| (Blocks::Text(blocks), header))
    };
    let Some((mut blocks, header)) = opened else {
        return Ok(None);
    };
    if header.rows == 0 {
        return Err(crate::error::Error::table(
            crate::error::Format::Readout,
            path,
            "the table holds no localization",
        ));
    }
    let mut raw: Vec<Row> = Vec::with_capacity(
        usize::try_from(header.rows)
            .expect("a localization table fits the address space")
            .min(BLOCK),
    );
    let mut read = 0u64;
    loop {
        let added = blocks.read(&mut raw)?;
        if added == 0 {
            break;
        }
        read += added as u64;
        if !report(read, header.rows) {
            return Ok(None);
        }
    }
    assert_eq!(
        read, header.rows,
        "a localization table holds the rows it counted"
    );
    let first = raw
        .iter()
        .map(|row| row.time)
        .min()
        .expect("a nonempty table");
    let last = raw
        .iter()
        .map(|row| row.time)
        .max()
        .expect("a nonempty table");
    let shift = shift_of(path, first, last, frames, header.shift)?;
    let place = Place { level, shift };
    let mut rows: Vec<Localization> = raw
        .into_iter()
        .enumerate()
        .map(|(at, row)| place.row(path, at as u64, row))
        .collect::<Result<_, _>>()?;
    rows.sort_by_key(|row| row.time);
    Ok(Some(Reader {
        pixel: header.pixel,
        width: header.width,
        height: header.height,
        volume: header.volume,
        photons: header.photons,
        total: header.rows,
        rows,
        start: 0,
    }))
}

impl Reader {
    pub fn pixel(&self) -> f32 {
        self.pixel
    }

    pub fn width(&self) -> u32 {
        self.width
    }

    pub fn height(&self) -> u32 {
        self.height
    }

    pub fn volume(&self) -> bool {
        self.volume
    }

    pub fn photons(&self) -> bool {
        self.photons
    }

    pub fn rows(&self) -> u64 {
        self.total
    }

    pub fn next(
        &mut self,
        _report: &mut dyn FnMut(u64, u64) -> bool,
    ) -> Result<Option<Frame<'_>>, Error> {
        if self.start == self.rows.len() {
            return Ok(None);
        }
        let time = self.rows[self.start].time;
        let mut end = self.start;
        while end < self.rows.len() && self.rows[end].time == time {
            end += 1;
        }
        let rows = &self.rows[self.start..end];
        self.start = end;
        Ok(Some(Frame { time, rows }))
    }
}

fn shift_of(
    path: &Path,
    first: u32,
    last: u32,
    frames: u32,
    declared: Option<u32>,
) -> Result<u32, Error> {
    let range = || {
        crate::error::Error::table(
            crate::error::Format::Readout,
            path,
            format!(
                "the table carries the frames {first} to {last} and the dataset holds {frames}"
            ),
        )
    };
    match declared {
        Some(0) if last < frames => Ok(0),
        Some(1) if first >= 1 && last - 1 < frames => Ok(1),
        Some(_) => Err(range()),
        None if first == 0 && last < frames => Ok(0),
        None if first >= 1 && last == frames => Ok(1),
        None if first >= 1 && last < frames => Err(crate::error::Error::table(
            crate::error::Format::Readout,
            path,
            format!(
                "the table carries the frames {first} to {last} and the dataset holds {frames}, which fits a frame numbering that starts at either zero or one"
            ),
        )),
        None => Err(range()),
    }
}

pub(super) fn normalize(name: &str) -> String {
    name.chars()
        .filter(|character| character.is_ascii_alphanumeric())
        .map(|character| character.to_ascii_lowercase())
        .collect()
}

pub(super) fn frame(path: &Path, value: f64, at: u64) -> Result<u32, Error> {
    if !(0.0..=f64::from(u32::MAX)).contains(&value)
        || (value - value.round()).abs() > FRAME_TOLERANCE
    {
        return Err(crate::error::Error::table(
            crate::error::Format::Readout,
            path,
            format!("the row {at} carries the frame {value}"),
        ));
    }
    Ok(value.round() as u32)
}

pub(super) fn group(path: &Path, value: f64, at: u64) -> Result<Option<u32>, Error> {
    if value == -1.0 {
        return Ok(None);
    }
    if !(0.0..=f64::from(u32::MAX)).contains(&value)
        || (value - value.round()).abs() > FRAME_TOLERANCE
    {
        return Err(crate::error::Error::table(
            crate::error::Format::Readout,
            path,
            format!("the row {at} carries the group {value}"),
        ));
    }
    Ok(Some(value.round() as u32))
}

pub(super) fn narrow(path: &Path, value: f64, at: u64) -> Result<f32, Error> {
    let narrowed = value as f32;
    if !narrowed.is_finite() {
        return Err(crate::error::Error::table(
            crate::error::Format::Readout,
            path,
            format!("the row {at} carries the value {value}"),
        ));
    }
    Ok(narrowed)
}
