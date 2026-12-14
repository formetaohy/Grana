use serde::de::Error as _;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use sha2::{Digest as _, Sha256};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Digest([u8; 32]);

impl Serialize for Digest {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.hex())
    }
}

impl<'de> Deserialize<'de> for Digest {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        Self::parse(&text)
            .ok_or_else(|| D::Error::custom("a plugin digest holds 64 hexadecimal digits"))
    }
}

impl Digest {
    pub fn of(bytes: &[u8]) -> Self {
        Self(Sha256::digest(bytes).into())
    }

    pub fn parse(text: &str) -> Option<Self> {
        if text.len() != 64 {
            return None;
        }
        let mut bytes = [0u8; 32];
        for (slot, pair) in text.as_bytes().as_chunks::<2>().0.iter().enumerate() {
            let digits = std::str::from_utf8(pair).ok()?;
            bytes[slot] = u8::from_str_radix(digits, 16).ok()?;
        }
        Some(Self(bytes))
    }

    pub fn hex(self) -> String {
        let mut text = String::with_capacity(64);
        for byte in self.0 {
            text.push_str(&format!("{byte:02x}"));
        }
        text
    }

    pub fn bytes(self) -> [u8; 32] {
        self.0
    }
}

impl std::fmt::Display for Digest {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "{}", self.hex())
    }
}

#[cfg(test)]
mod tests {
    use super::Digest;

    #[test]
    fn a_digest_round_trips_through_hex() {
        let digest = Digest::of(b"grana plugin");
        assert_eq!(Digest::parse(&digest.hex()), Some(digest));
        assert_eq!(digest.hex().len(), 64);
    }

    #[test]
    fn a_malformed_digest_is_refused() {
        assert_eq!(Digest::parse("xyz"), None);
        assert_eq!(Digest::parse(&"zz".repeat(32)), None);
        assert_eq!(Digest::parse(&"ab".repeat(31)), None);
    }

    #[test]
    fn a_digest_serializes_as_its_hex() {
        let digest = Digest::of(b"grana plugin");
        let text = serde_json::to_string(&digest).expect("a digest serializes");
        assert_eq!(text, format!("\"{}\"", digest.hex()));
        let parsed: Digest = serde_json::from_str(&text).expect("a digest parses");
        assert_eq!(parsed, digest);
        assert!(serde_json::from_str::<Digest>("\"xyz\"").is_err());
    }

    #[test]
    fn distinct_bytes_carry_distinct_digests() {
        assert_ne!(Digest::of(b"a"), Digest::of(b"b"));
    }
}
