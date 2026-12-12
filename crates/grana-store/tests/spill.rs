use std::any::Any;
use std::io::Write;
use std::sync::Arc;
use std::time::{Duration, Instant};

use grana_store::{Decode, Payload, SpillStore};

struct Blob(Vec<u8>);

impl Payload for Blob {
    fn encode(&self) -> Vec<u8> {
        self.0.clone()
    }

    fn encode_to(&self, sink: &mut dyn Write) -> std::io::Result<()> {
        sink.write_all(&self.0)
    }

    fn stored_bytes(&self) -> u64 {
        self.0.len() as u64
    }

    fn into_any(self: Arc<Self>) -> Arc<dyn Any + Send + Sync> {
        self
    }
}

impl Decode for Blob {
    fn decode(bytes: &[u8]) -> Option<Self> {
        Some(Blob(bytes.to_vec()))
    }
}

#[test]
fn over_budget_entries_spill_from_the_writer_thread() {
    let store = SpillStore::temporary(4096).expect("a spill store with a small budget");
    let mut ids = Vec::new();
    for value in 0..16u8 {
        ids.push(
            store
                .insert(Blob(vec![value; 1024]))
                .expect("insert records the entry without waiting for the spill"),
        );
    }
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        if store.stats().spilled() > 0 {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "the spill writer never drained the resident entries"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    for (value, id) in ids.iter().enumerate() {
        let loaded = store.load(*id).expect("a spilled entry loads back");
        assert_eq!(loaded.0, vec![value as u8; 1024]);
    }
}
