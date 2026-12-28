use std::io::Read;
use std::ops::{Deref, DerefMut};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use grana_base::codec::{Decoder, Encoder, Fault};
use grana_base::sync::Cancel;
use grana_store::SpillStore;

pub(crate) trait Encode {
    fn encode(&self, writer: &mut Encoder<'_>);
}

const RESERVE: usize = 1 << 16;

pub(crate) fn reserve(count: usize) -> usize {
    count.min(RESERVE)
}

pub(crate) trait Decode: Sized {
    fn decode(reader: &mut Reader<'_>) -> Result<Self, Fault>;
}

pub(crate) struct Reader<'a> {
    decoder: Decoder<'a>,
    store: Arc<SpillStore>,
}

impl<'a> Reader<'a> {
    pub(crate) fn new(
        source: &'a mut dyn Read,
        length: usize,
        store: Arc<SpillStore>,
        cancel: &'a Cancel,
        report: &'a mut dyn FnMut(usize),
    ) -> Self {
        Self {
            decoder: Decoder::stream(source, length, cancel, report),
            store,
        }
    }

    pub(crate) fn store(&self) -> &Arc<SpillStore> {
        &self.store
    }
}

impl<'a> Deref for Reader<'a> {
    type Target = Decoder<'a>;

    fn deref(&self) -> &Self::Target {
        &self.decoder
    }
}

impl DerefMut for Reader<'_> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.decoder
    }
}

macro_rules! encode_primitive {
    ($type:ty, $method:ident) => {
        impl Encode for $type {
            fn encode(&self, writer: &mut Encoder<'_>) {
                writer.$method(*self);
            }
        }
    };
}

encode_primitive!(bool, bool);
encode_primitive!(u8, u8);
encode_primitive!(u16, u16);
encode_primitive!(u32, u32);
encode_primitive!(i32, i32);
encode_primitive!(u64, u64);
encode_primitive!(f32, f32);
encode_primitive!(f64, f64);

impl Encode for String {
    fn encode(&self, writer: &mut Encoder<'_>) {
        writer.string(self);
    }
}

const PATH_BYTES_LIMIT: usize = 1 << 20;

#[cfg(windows)]
fn path_units(path: &Path) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;

    path.as_os_str().encode_wide().collect()
}

#[cfg(not(windows))]
fn path_units(path: &Path) -> Vec<u16> {
    path.to_string_lossy().encode_utf16().collect()
}

#[cfg(windows)]
fn path_from_units(units: &[u16]) -> PathBuf {
    use std::os::windows::ffi::OsStringExt;

    PathBuf::from(std::ffi::OsString::from_wide(units))
}

#[cfg(not(windows))]
fn path_from_units(units: &[u16]) -> PathBuf {
    PathBuf::from(String::from_utf16_lossy(units))
}

impl Encode for PathBuf {
    fn encode(&self, writer: &mut Encoder<'_>) {
        let units = path_units(self);
        let mut bytes = Vec::with_capacity(units.len() * 2);
        for unit in units {
            bytes.extend_from_slice(&unit.to_le_bytes());
        }
        writer.blob(&bytes);
    }
}

impl<T: Encode + ?Sized> Encode for Arc<T> {
    fn encode(&self, writer: &mut Encoder<'_>) {
        (**self).encode(writer);
    }
}

impl<T: Encode + ?Sized> Encode for &T {
    fn encode(&self, writer: &mut Encoder<'_>) {
        (**self).encode(writer);
    }
}

macro_rules! decode_primitive {
    ($type:ty, $method:ident) => {
        impl Decode for $type {
            fn decode(reader: &mut Reader<'_>) -> Result<Self, Fault> {
                reader.$method()
            }
        }
    };
}

decode_primitive!(bool, bool);
decode_primitive!(u8, u8);
decode_primitive!(u16, u16);
decode_primitive!(u32, u32);
decode_primitive!(i32, i32);
decode_primitive!(u64, u64);
decode_primitive!(f32, f32);
decode_primitive!(f64, f64);
decode_primitive!(String, string);

impl Decode for PathBuf {
    fn decode(reader: &mut Reader<'_>) -> Result<Self, Fault> {
        let bytes = reader.blob()?;
        if bytes.len() > PATH_BYTES_LIMIT || bytes.len() % 2 != 0 {
            return Err("the project path exceeds its byte limit");
        }
        let units = bytes
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| u16::from_le_bytes(*pair))
            .collect::<Vec<_>>();
        Ok(path_from_units(&units))
    }
}

impl<T: Decode> Decode for Arc<T> {
    fn decode(reader: &mut Reader<'_>) -> Result<Self, Fault> {
        Ok(Arc::new(T::decode(reader)?))
    }
}
