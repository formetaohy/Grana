use serde::{Deserialize, Serialize};

use crate::Digest;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Pinned {
    name: String,
    #[serde(rename = "sha256")]
    digest: Digest,
}

impl Pinned {
    pub fn new(name: impl Into<String>, digest: Digest) -> Self {
        let name = name.into();
        assert!(
            !name.trim().is_empty(),
            "a pinned plugin names the plugin it calls"
        );
        Self { name, digest }
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn digest(&self) -> Digest {
        self.digest
    }
}

#[cfg(test)]
mod tests {
    use super::Pinned;
    use crate::Digest;

    #[test]
    fn a_pin_round_trips_through_toml() {
        let pinned = Pinned::new("reference", Digest::of(b"reference plugin"));
        let text = toml::to_string(&Pinned {
            name: pinned.name().to_string(),
            digest: pinned.digest(),
        })
        .expect("a pin serializes");
        assert!(text.contains("sha256"));
        let parsed = toml::from_str::<Pinned>(&text).expect("a pin parses");
        assert_eq!(parsed, pinned);
    }

    #[test]
    fn a_pin_without_a_digest_is_refused() {
        assert!(toml::from_str::<Pinned>("name = \"reference\"").is_err());
    }
}
