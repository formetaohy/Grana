use std::io::{Read, Write};

use grana_store::Scratch;

const STREAM_BYTES: usize = 1 << 20;

pub struct Spill {
    scratch: Scratch,
    dims: [u32; 3],
}

impl Spill {
    pub fn create(dims: [u32; 3]) -> Result<Self, String> {
        if dims.contains(&0) {
            return Err("a spill volume spans at least one voxel per axis".to_string());
        }
        let bytes = voxels(dims) * 4;
        let scratch = Scratch::acquire(bytes).map_err(|error| error.to_string())?;
        Ok(Self { scratch, dims })
    }

    pub fn dims(&self) -> [u32; 3] {
        self.dims
    }

    pub fn bytes(&self) -> u64 {
        voxels(self.dims) * 4
    }

    pub fn write_region(
        &mut self,
        origin: [u32; 3],
        dims: [u32; 3],
        values: &[f32],
    ) -> Result<(), String> {
        self.check_region(origin, dims)?;
        let expected = voxels(dims) as usize;
        if values.len() != expected {
            return Err(format!(
                "a spill region of {expected} voxels was given {} values",
                values.len()
            ));
        }
        if expected == 0 {
            return Ok(());
        }
        let stride_x = self.dims[0] as usize;
        let stride_y = self.dims[1] as usize;
        let row_bytes = dims[0] as usize * 4;
        let bytes = self
            .scratch
            .bytes_mut()
            .map_err(|error| error.to_string())?;
        for z in 0..dims[2] as usize {
            for y in 0..dims[1] as usize {
                let local = dims[0] as usize * (y + dims[1] as usize * z);
                let global = (origin[0] as usize)
                    + stride_x * ((origin[1] as usize + y) + stride_y * (origin[2] as usize + z));
                let source = &values[local..local + dims[0] as usize];
                let start = global * 4;
                bytes[start..start + row_bytes].copy_from_slice(bytemuck::cast_slice(source));
            }
        }
        Ok(())
    }

    pub fn read_region(&self, origin: [u32; 3], dims: [u32; 3]) -> Result<Vec<f32>, String> {
        self.check_region(origin, dims)?;
        let expected = voxels(dims) as usize;
        let mut values = vec![0.0f32; expected];
        if expected == 0 {
            return Ok(values);
        }
        let stride_x = self.dims[0] as usize;
        let stride_y = self.dims[1] as usize;
        let row_bytes = dims[0] as usize * 4;
        let bytes = self
            .scratch
            .bytes()
            .ok_or_else(|| "the spill volume is not mapped".to_string())?;
        for z in 0..dims[2] as usize {
            for y in 0..dims[1] as usize {
                let local = dims[0] as usize * (y + dims[1] as usize * z);
                let global = (origin[0] as usize)
                    + stride_x * ((origin[1] as usize + y) + stride_y * (origin[2] as usize + z));
                let start = global * 4;
                let row = &bytes[start..start + row_bytes];
                let row = bytemuck::try_cast_slice::<u8, f32>(row)
                    .map_err(|error| format!("the spill row is not aligned: {error}"))?;
                values[local..local + dims[0] as usize].copy_from_slice(row);
            }
        }
        Ok(values)
    }

    fn check_region(&self, origin: [u32; 3], dims: [u32; 3]) -> Result<(), String> {
        for axis in 0..3 {
            let end = origin[axis]
                .checked_add(dims[axis])
                .ok_or_else(|| "a spill region overflows its coordinates".to_string())?;
            if end > self.dims[axis] {
                return Err(format!(
                    "a spill region lies outside the {}x{}x{} volume",
                    self.dims[0], self.dims[1], self.dims[2]
                ));
            }
        }
        Ok(())
    }

    pub fn write_to(&self, writer: &mut impl Write) -> Result<(), String> {
        let file = self.scratch.handle();
        let mut buffer = vec![0u8; STREAM_BYTES.min(self.bytes() as usize).max(4)];
        let mut offset = 0u64;
        let total = self.bytes();
        while offset < total {
            let length = (total - offset).min(buffer.len() as u64) as usize;
            Scratch::pread(&file, offset, &mut buffer[..length])
                .map_err(|error| format!("failed to read the spill volume: {error}"))?;
            writer
                .write_all(&buffer[..length])
                .map_err(|error| format!("failed to write the spill volume: {error}"))?;
            offset += length as u64;
        }
        Ok(())
    }

    pub fn read_from(&mut self, reader: &mut impl Read) -> Result<(), String> {
        let file = self.scratch.handle();
        let total = self.bytes();
        let mut buffer = vec![0u8; STREAM_BYTES.min(total as usize).max(4)];
        let mut offset = 0u64;
        while offset < total {
            let wanted = (total - offset).min(buffer.len() as u64) as usize;
            let mut filled = 0usize;
            while filled < wanted {
                let count = reader
                    .read(&mut buffer[filled..wanted])
                    .map_err(|error| format!("failed to read the spill volume: {error}"))?;
                if count == 0 {
                    return Err(format!(
                        "the spill source ended after {offset} of {total} bytes"
                    ));
                }
                filled += count;
            }
            Scratch::pwrite(&file, offset, &buffer[..wanted])
                .map_err(|error| format!("failed to write the spill volume: {error}"))?;
            offset += wanted as u64;
        }
        let mut extra = [0u8; 1];
        if reader
            .read(&mut extra)
            .map_err(|error| format!("failed to read the spill volume: {error}"))?
            != 0
        {
            return Err(format!("the spill source holds more than {total} bytes"));
        }
        Ok(())
    }

    pub fn copy_from(&mut self, other: &Spill) -> Result<(), String> {
        if self.dims != other.dims {
            return Err("a spill volume copies only into a volume of the same shape".to_string());
        }
        let source = other.scratch.handle();
        let target = self.scratch.handle();
        let total = self.bytes();
        let mut buffer = vec![0u8; STREAM_BYTES.min(total as usize).max(4)];
        let mut offset = 0u64;
        while offset < total {
            let length = (total - offset).min(buffer.len() as u64) as usize;
            Scratch::pread(&source, offset, &mut buffer[..length])
                .map_err(|error| format!("failed to read the spill volume: {error}"))?;
            Scratch::pwrite(&target, offset, &buffer[..length])
                .map_err(|error| format!("failed to write the spill volume: {error}"))?;
            offset += length as u64;
        }
        Ok(())
    }

    pub fn visit_chunks(
        &self,
        mut visit: impl FnMut(&[f32]) -> Result<(), String>,
    ) -> Result<(), String> {
        let file = self.scratch.handle();
        let total = self.bytes();
        let mut buffer = vec![0u8; STREAM_BYTES.min(total as usize).max(4)];
        let mut offset = 0u64;
        while offset < total {
            let length = (total - offset).min(buffer.len() as u64) as usize;
            Scratch::pread(&file, offset, &mut buffer[..length])
                .map_err(|error| format!("failed to read the spill volume: {error}"))?;
            let values = bytemuck::try_cast_slice::<u8, f32>(&buffer[..length])
                .map_err(|error| format!("the spill chunk is not aligned: {error}"))?;
            visit(values)?;
            offset += length as u64;
        }
        Ok(())
    }

    pub fn min_max(&self) -> Result<(f32, f32), String> {
        let mut low = f32::INFINITY;
        let mut high = f32::NEG_INFINITY;
        self.visit_chunks(|values| {
            for value in values {
                low = low.min(*value);
                high = high.max(*value);
            }
            Ok(())
        })?;
        Ok((low, high))
    }

    pub fn validate(&self) -> Result<(), String> {
        self.visit_chunks(|values| {
            if values
                .iter()
                .any(|value| !value.is_finite() || *value < 0.0)
            {
                Err("the multi-view deconvolution diverged".to_string())
            } else {
                Ok(())
            }
        })
    }

    pub fn read_all(&self) -> Result<Vec<f32>, String> {
        let mut values = vec![0.0f32; voxels(self.dims) as usize];
        let bytes = bytemuck::cast_slice_mut(&mut values);
        let file = self.scratch.handle();
        Scratch::pread(&file, 0, bytes)
            .map_err(|error| format!("failed to read the spill volume: {error}"))?;
        Ok(values)
    }
}

fn voxels(dims: [u32; 3]) -> u64 {
    u64::from(dims[0]) * u64::from(dims[1]) * u64::from(dims[2])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spill_reads_and_writes_regions_and_streams_to_checkpoints() {
        let dims = [4, 3, 2];
        let mut spill = Spill::create(dims).unwrap();
        assert_eq!(spill.read_region([0, 0, 0], dims).unwrap(), vec![0.0; 24]);
        spill
            .write_region([1, 1, 0], [2, 2, 1], &[1.0, 2.0, 3.0, 4.0])
            .unwrap();
        let region = spill.read_region([1, 1, 0], [2, 2, 1]).unwrap();
        assert_eq!(region, vec![1.0, 2.0, 3.0, 4.0]);
        let all = spill.read_all().unwrap();
        assert_eq!(all[5], 1.0);
        assert_eq!(all[2 + 4 * 2], 4.0);
        assert_eq!(spill.min_max().unwrap(), (0.0, 4.0));
        spill.validate().unwrap();
        let mut copy = Spill::create(dims).unwrap();
        copy.copy_from(&spill).unwrap();
        assert_eq!(copy.read_all().unwrap(), all);
        let mut bytes = Vec::new();
        spill.write_to(&mut bytes).unwrap();
        assert_eq!(bytes.len(), 24 * 4);
        let mut loaded = Spill::create(dims).unwrap();
        loaded.read_from(&mut bytes.as_slice()).unwrap();
        assert_eq!(loaded.read_all().unwrap(), all);
        spill.write_region([0, 0, 0], [1, 1, 1], &[-1.0]).unwrap();
        assert!(spill.validate().is_err());
    }
}
