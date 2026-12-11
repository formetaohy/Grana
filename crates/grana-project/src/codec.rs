use std::io::Read;
use std::ops::{Deref, DerefMut};
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use grana_codec::{Decoder, Encoder, Fault};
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
    schema: u32,
}

impl<'a> Reader<'a> {
    pub(crate) fn new(
        source: &'a mut dyn Read,
        length: usize,
        store: Arc<SpillStore>,
        cancel: &'a AtomicBool,
        report: &'a mut dyn FnMut(usize),
        schema: u32,
    ) -> Self {
        Self {
            decoder: Decoder::stream(source, length, cancel, report),
            store,
            schema,
        }
    }

    pub(crate) fn store(&self) -> &Arc<SpillStore> {
        &self.store
    }

    pub(crate) fn schema(&self) -> u32 {
        self.schema
    }

    pub(crate) fn since(&self, schema: u32) -> bool {
        self.schema >= schema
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

const PATH_SCHEMA: u32 = 115;
const PATH_BYTES_LIMIT: usize = 1 << 20;

impl Encode for PathBuf {
    fn encode(&self, writer: &mut Encoder<'_>) {
        let mut bytes = Vec::with_capacity(self.as_os_str().len() * 2);
        for unit in self.as_os_str().encode_wide() {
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
        if reader.since(PATH_SCHEMA) {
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
            Ok(PathBuf::from(std::ffi::OsString::from_wide(&units)))
        } else {
            Ok(PathBuf::from(reader.string()?))
        }
    }
}

impl<T: Decode> Decode for Arc<T> {
    fn decode(reader: &mut Reader<'_>) -> Result<Self, Fault> {
        Ok(Arc::new(T::decode(reader)?))
    }
}
