#[cfg(feature = "zstd")]
mod enabled {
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
}

#[cfg(feature = "zstd")]
pub(crate) use enabled::Decoder;

#[cfg(not(feature = "zstd"))]
pub(crate) struct Decoder;

#[cfg(not(feature = "zstd"))]
impl Decoder {
    pub(crate) fn new() -> Self {
        Self
    }

    pub(crate) fn decode(&mut self, _input: &[u8], _limit: usize) -> Result<Vec<u8>, String> {
        Err("the zstd feature is not compiled".to_string())
    }
}
