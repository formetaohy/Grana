use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Deserializer, Serialize, Serializer, de, ser::SerializeSeq};

const LIMIT: usize = 1 << 20;

pub(crate) fn encode(path: &Path) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(path.as_os_str().len() * 2);
    for unit in path.as_os_str().encode_wide() {
        bytes.extend_from_slice(&unit.to_le_bytes());
    }
    bytes
}

pub(crate) fn decode(bytes: &[u8]) -> Result<PathBuf, String> {
    if bytes.len() > LIMIT {
        return Err("the stored path exceeds its byte limit".to_string());
    }
    if !bytes.len().is_multiple_of(2) {
        return Err("the stored path byte length is odd".to_string());
    }
    let units = bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| u16::from_le_bytes(*pair))
        .collect::<Vec<_>>();
    Ok(PathBuf::from(std::ffi::OsString::from_wide(&units)))
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct PathText(PathBuf);

impl PathText {
    pub(crate) fn new(path: &Path) -> Self {
        Self(path.to_path_buf())
    }

    pub(crate) fn path(&self) -> &Path {
        &self.0
    }
}

impl Serialize for PathText {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        let bytes = encode(&self.0);
        let mut sequence = serializer.serialize_seq(Some(bytes.len()))?;
        for byte in &bytes {
            sequence.serialize_element(byte)?;
        }
        sequence.end()
    }
}

impl<'de> Deserialize<'de> for PathText {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Stored {
            Bytes(Vec<u8>),
            Text(String),
        }
        match Stored::deserialize(deserializer)? {
            Stored::Bytes(bytes) => Ok(Self(decode(&bytes).map_err(de::Error::custom)?)),
            Stored::Text(text) => Ok(Self(PathBuf::from(text))),
        }
    }
}
