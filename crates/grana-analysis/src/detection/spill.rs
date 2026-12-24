use std::mem::size_of;

use grana_base::fault::Fault;
use grana_store::Scratch;

pub(super) enum Storage {
    Memory(Vec<f32>),
    Spill(Scratch),
}

impl Storage {
    pub(super) fn floats(&self, offset: usize, length: usize) -> &[f32] {
        match self {
            Self::Memory(values) => &values[offset..offset + length],
            Self::Spill(scratch) => {
                let start = offset * size_of::<f32>();
                let end = start + length * size_of::<f32>();
                let bytes = scratch
                    .bytes()
                    .and_then(|bytes| bytes.get(start..end))
                    .expect("the detection spill holds its bytes");
                bytemuck::cast_slice(bytes)
            }
        }
    }

    pub(super) fn invert(&mut self, min: f32, max: f32, count: usize) {
        let flip = |value: &mut f32| *value = min + max - *value;
        self.map_in_place(count, flip);
    }

    pub(super) fn subtract(&mut self, background: &[f32], count: usize) {
        let mut index = 0usize;
        self.map_in_place(count, |value| {
            *value -= background[index];
            index += 1;
        });
    }

    pub(super) fn restore(&mut self, background: &[f32], count: usize) {
        let mut index = 0usize;
        self.map_in_place(count, |value| {
            *value += background[index];
            index += 1;
        });
    }

    fn map_in_place(&mut self, count: usize, map: impl FnMut(&mut f32)) {
        match self {
            Self::Memory(values) => values[..count].iter_mut().for_each(map),
            Self::Spill(scratch) => {
                let bytes = scratch
                    .bytes_mut()
                    .expect("the detection spill holds its bytes");
                let values: &mut [f32] =
                    bytemuck::cast_slice_mut(&mut bytes[..count * size_of::<f32>()]);
                values.iter_mut().for_each(map);
            }
        }
    }
}

pub(super) fn write(scratch: &mut Scratch, offset: usize, values: &[f32]) -> Result<(), Fault> {
    let start = offset * size_of::<f32>();
    let end = start + size_of_val(values);
    let bytes = scratch
        .bytes_mut()
        .map_err(|error| Fault::external(error.to_string()))?
        .get_mut(start..end)
        .expect("the detection spill holds its bytes");
    bytes.copy_from_slice(bytemuck::cast_slice(values));
    Ok(())
}

pub(super) fn acquire(bytes: u64) -> Result<Storage, Fault> {
    let scratch = Scratch::acquire(bytes).map_err(|error| Fault::external(error.to_string()))?;
    Ok(Storage::Spill(scratch))
}
