use grana_base::sync::Mutex;
use grana_core::Fingerprint;

use crate::slice::mix;

const FNV_BASE: u64 = 0xcbf2_9ce4_8422_2325;

pub(crate) struct IdentityCell {
    weak: Option<u64>,
    anonymous: u64,
    published: Mutex<Option<Fingerprint>>,
}

impl IdentityCell {
    pub(crate) fn new(weak: Option<u64>, anonymous: u64) -> Self {
        Self {
            weak,
            anonymous,
            published: Mutex::new(None),
        }
    }

    pub(crate) fn identity(&self) -> Option<u64> {
        self.published().map(namespace_of).or(self.weak)
    }

    pub(crate) fn namespace(&self) -> u64 {
        self.identity().unwrap_or(self.anonymous)
    }

    pub(crate) fn publish(&self, fingerprint: Fingerprint) {
        *self.held() = Some(fingerprint);
    }

    fn published(&self) -> Option<Fingerprint> {
        *self.held()
    }

    fn held(&self) -> grana_base::sync::MutexGuard<'_, Option<Fingerprint>> {
        self.published.lock_or_reset(|held| {
            *held = None;
            grana_base::alert!(
                "the dataset identity was reset after its lock was poisoned, so the full fingerprint is unpublished"
            );
        })
    }
}

fn namespace_of(fingerprint: Fingerprint) -> u64 {
    let hash = mix(FNV_BASE, b"grana-content-namespace");
    mix(hash, &fingerprint.bytes())
}
