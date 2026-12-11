#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Digest(u128);

impl Digest {
    pub fn of(bytes: &[u8]) -> Self {
        Self(xxhash_rust::xxh3::xxh3_128(bytes))
    }

    pub fn of_payload(payload: &dyn crate::page::Payload) -> std::io::Result<Self> {
        let mut sink = DigestWriter::new();
        payload.encode_to(&mut sink)?;
        Ok(sink.finish())
    }
}

pub(crate) struct Digester(xxhash_rust::xxh3::Xxh3);

impl Digester {
    pub(crate) fn new() -> Self {
        Self(xxhash_rust::xxh3::Xxh3::new())
    }

    pub(crate) fn update(&mut self, bytes: &[u8]) {
        self.0.update(bytes);
    }

    pub(crate) fn finish(self) -> Digest {
        Digest(self.0.digest128())
    }
}

pub(crate) struct DigestWriter(Digester);

impl DigestWriter {
    pub(crate) fn new() -> Self {
        Self(Digester::new())
    }

    pub(crate) fn finish(self) -> Digest {
        self.0.finish()
    }
}

impl std::io::Write for DigestWriter {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.update(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}
