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
