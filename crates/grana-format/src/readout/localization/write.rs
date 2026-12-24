use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use hdf5_pure::{AttrValue, CompoundTypeBuilder, Datatype, FileBuilder};

use crate::readout::error::Error;

const UM_PER_NM: f32 = 0.001;

pub struct Metadata {
    frames: u32,
    width: u32,
    height: u32,
    pixel_um: f32,
    volume: bool,
    origin: [f32; 3],
}

impl Metadata {
    pub fn new(
        frames: u32,
        width: u32,
        height: u32,
        pixel_um: f32,
        volume: bool,
        origin: [f32; 3],
    ) -> Self {
        assert!(frames > 0, "a localization table covers a frame");
        assert!(
            width > 0 && height > 0,
            "a localization table covers a positive camera field"
        );
        assert!(
            pixel_um.is_finite() && pixel_um > 0.0,
            "a localization table carries a positive camera pixel"
        );
        assert!(
            origin.iter().all(|value| value.is_finite()),
            "a localization table starts at a finite world origin"
        );
        Self {
            frames,
            width,
            height,
            pixel_um,
            volume,
            origin,
        }
    }

    fn pixel_nm(&self) -> f32 {
        self.pixel_um / UM_PER_NM
    }

    fn pixel_nm_exact(&self) -> f64 {
        self.pixel_nm()
            .to_string()
            .parse()
            .expect("a finite f32 formats to a finite decimal")
    }

    fn row_bytes(&self) -> usize {
        if self.volume { 32 } else { 28 }
    }
}

pub struct Table {
    path: PathBuf,
    metadata: Metadata,
    encoded: Vec<u8>,
    groups: Vec<Option<u32>>,
    rows: u64,
}

impl Table {
    pub fn new(path: &Path, metadata: Metadata) -> Result<Self, Error> {
        datatype(metadata.volume, false).map_err(|error| {
            crate::error::Error::write(crate::error::Format::Readout, path, error.to_string())
        })?;
        Ok(Self {
            path: path.to_path_buf(),
            metadata,
            encoded: Vec::new(),
            groups: Vec::new(),
            rows: 0,
        })
    }

    pub fn push(
        &mut self,
        time: u32,
        center: [f32; 3],
        sigma: [f32; 3],
        quality: f32,
        group: Option<u32>,
    ) -> Result<bool, Error> {
        if !center.iter().all(|value| value.is_finite()) {
            return Err(crate::error::Error::write(
                crate::error::Format::Readout,
                &self.path,
                "a localization lies at an infinite center",
            ));
        }
        if !sigma.iter().all(|value| value.is_finite() && *value > 0.0) {
            return Err(crate::error::Error::write(
                crate::error::Format::Readout,
                &self.path,
                "a localization carries a non-positive precision",
            ));
        }
        let origin = self.metadata.origin;
        let x = (center[0] - origin[0]) / UM_PER_NM;
        let y = (center[1] - origin[1]) / UM_PER_NM;
        let z = (center[2] - origin[2]) / UM_PER_NM;
        let lpx = sigma[0] / UM_PER_NM;
        let lpy = sigma[1] / UM_PER_NM;
        let lpz = sigma[2] / UM_PER_NM;
        if ![x, y, z, lpx, lpy, lpz, quality]
            .iter()
            .all(|value| value.is_finite())
        {
            return Err(crate::error::Error::write(
                crate::error::Format::Readout,
                &self.path,
                "a localization carries non-finite values",
            ));
        }
        let pixel_nm = self.metadata.pixel_nm_exact();
        let width_nm = f64::from(self.metadata.width) * pixel_nm;
        let height_nm = f64::from(self.metadata.height) * pixel_nm;
        if !(f64::from(x) >= 0.0
            && f64::from(y) >= 0.0
            && f64::from(x) < width_nm
            && f64::from(y) < height_nm)
        {
            return Ok(false);
        }
        self.encoded.extend_from_slice(&time.to_le_bytes());
        self.encoded.extend_from_slice(&x.to_le_bytes());
        self.encoded.extend_from_slice(&y.to_le_bytes());
        if self.metadata.volume {
            self.encoded.extend_from_slice(&z.to_le_bytes());
        }
        for value in [quality, lpx, lpy, lpz] {
            self.encoded.extend_from_slice(&value.to_le_bytes());
        }
        self.groups.push(group);
        self.rows += 1;
        Ok(true)
    }

    pub fn write(self) -> Result<(), Error> {
        if self.rows == 0 {
            return Err(crate::error::Error::write(
                crate::error::Format::Readout,
                &self.path,
                "the localization table holds no localization inside the field of view",
            ));
        }
        let grouped = self.groups.iter().any(Option::is_some);
        let compound = datatype(self.metadata.volume, grouped).map_err(|error| {
            crate::error::Error::write(crate::error::Format::Readout, &self.path, error.to_string())
        })?;
        let data = if grouped {
            self.with_groups()
        } else {
            self.encoded
        };
        let mut builder = FileBuilder::new();
        builder.set_attr("picasso_format", AttrValue::VarLenString("1.0".to_string()));
        builder
            .create_dataset("locs")
            .with_compound_data(compound, data, self.rows);
        write_metadata(&mut builder, &self.metadata);
        let file = grana_file::Atomic::file(&self.path).map_err(|error| {
            crate::error::Error::write(crate::error::Format::Readout, &self.path, error.to_string())
        })?;
        builder.write(file.staging()).map_err(|error| {
            crate::error::Error::write(crate::error::Format::Readout, &self.path, error.to_string())
        })?;
        file.commit().map_err(|error| {
            crate::error::Error::write(crate::error::Format::Readout, &self.path, error.to_string())
        })
    }

    fn with_groups(&self) -> Vec<u8> {
        let used: BTreeSet<u32> = self.groups.iter().flatten().copied().collect();
        let mut next_free = 0u32;
        let stride = self.metadata.row_bytes();
        let mut out = Vec::with_capacity(self.encoded.len() + self.groups.len() * 4);
        for (chunk, group) in self.encoded.chunks_exact(stride).zip(&self.groups) {
            out.extend_from_slice(chunk);
            let id = match group {
                Some(id) => *id,
                None => {
                    while used.contains(&next_free) {
                        next_free += 1;
                    }
                    let id = next_free;
                    next_free += 1;
                    id
                }
            };
            out.extend_from_slice(&id.to_le_bytes());
        }
        out
    }
}

fn write_metadata(builder: &mut FileBuilder, metadata: &Metadata) {
    let pixel_nm = metadata.pixel_nm();
    let json = format!(
        r#"[{{"Generated by": "Grana {version}"}}, {{"Pixelsize": {pixel_nm}, "Width": {width}, "Height": {height}, "Frames": {frames}}}]"#,
        version = env!("CARGO_PKG_VERSION"),
        pixel_nm = pixel_nm,
        width = metadata.width,
        height = metadata.height,
        frames = metadata.frames,
    );
    builder
        .create_dataset("metadata")
        .with_vlen_strings(&[json.as_str()])
        .with_shape(&[]);
}

fn datatype(volume: bool, grouped: bool) -> Result<Datatype, hdf5_pure::FormatError> {
    let builder = CompoundTypeBuilder::new()
        .u32_field("frame")
        .f32_field("x")
        .f32_field("y");
    let builder = if volume {
        builder.f32_field("z")
    } else {
        builder
    };
    let builder = builder
        .f32_field("photons")
        .f32_field("lpx")
        .f32_field("lpy")
        .f32_field("lpz");
    let builder = if grouped {
        builder.u32_field("group")
    } else {
        builder
    };
    builder.build()
}
