pub(crate) struct Decoder {
    context: ::zstd::zstd_safe::DCtx<'static>,
}

fn dst_too_small(code: ::zstd::zstd_safe::ErrorCode) -> bool {
    code == (::zstd::zstd_safe::zstd_sys::ZSTD_ErrorCode::ZSTD_error_dstSize_tooSmall as usize)
        .wrapping_neg()
}

impl Decoder {
    pub(crate) fn new() -> Self {
        Self {
            context: Default::default(),
        }
    }

    pub(crate) fn decode(&mut self, input: &[u8], limit: usize) -> Result<Vec<u8>, String> {
        let ceiling = input
            .len()
            .saturating_mul(2048)
            .saturating_add(64 * 1024 * 1024);
        let hinted = ::zstd::zstd_safe::get_frame_content_size(input)
            .ok()
            .flatten()
            .and_then(|size| usize::try_from(size).ok());
        let mut capacity = match hinted {
            Some(size) => size.min(limit).min(ceiling),
            None => limit
                .min(ceiling)
                .min(input.len().saturating_mul(8).max(64 * 1024)),
        };
        loop {
            let mut decoded = Vec::with_capacity(capacity);
            match self.context.decompress(&mut decoded, input) {
                Ok(_) => return Ok(decoded),
                Err(code) if dst_too_small(code) => {
                    if capacity >= limit {
                        return Err(format!(
                            "the zstd stream decodes past the {limit}-byte limit"
                        ));
                    }
                    capacity = capacity
                        .saturating_mul(4)
                        .saturating_add(64 * 1024)
                        .min(limit);
                }
                Err(code) => {
                    return Err(format!(
                        "the zstd stream is invalid: {}",
                        ::zstd::zstd_safe::get_error_name(code)
                    ));
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(payload: &[u8]) -> Vec<u8> {
        ::zstd::encode_all(payload, 3).expect("the frame compresses")
    }

    #[test]
    fn decodes_exactly_and_reuses_the_context() {
        let mut decoder = Decoder::new();
        let payload: Vec<u8> = (0..10_000u32).map(|index| (index % 251) as u8).collect();
        let packed = frame(&payload);
        assert_eq!(
            decoder.decode(&packed, payload.len()).expect("decode"),
            payload
        );
        assert_eq!(
            decoder.decode(&packed, payload.len()).expect("reuse"),
            payload
        );
    }

    #[test]
    fn overlong_and_corrupt_streams_are_rejected() {
        let mut decoder = Decoder::new();
        let packed = frame(&[9u8; 1024]);
        assert!(decoder.decode(&packed, 512).is_err(), "past the limit");
        let mut corrupt = packed.clone();
        let at = corrupt.len() / 2;
        corrupt[at] ^= 0xff;
        assert!(decoder.decode(&corrupt, 1024).is_err(), "corrupt payload");
        assert_eq!(
            decoder.decode(&frame(&[]), 16).expect("empty frame"),
            Vec::<u8>::new()
        );
    }
}
