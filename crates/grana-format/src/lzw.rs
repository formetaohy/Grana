#[cfg(feature = "lzw")]
use weezl::BitOrder;
#[cfg(feature = "lzw")]
use weezl::decode::Decoder;

#[cfg(feature = "lzw")]
pub(crate) fn decode(input: &[u8], expected: usize, kind: &str) -> Result<Vec<u8>, String> {
    use weezl::LzwStatus;
    let mut decoder = Decoder::with_tiff_size_switch(BitOrder::Msb, 8);
    let mut decoded = vec![0u8; expected];
    let mut filled = 0usize;
    let mut rest = input;
    loop {
        if filled == decoded.len() {
            let mut probe = [0u8; 1];
            let result = decoder.decode_bytes(rest, &mut probe);
            result
                .status
                .map_err(|error| format!("the {kind} LZW stream is invalid: {error}"))?;
            if result.consumed_out > 0 {
                return Err(format!(
                    "the {kind} LZW stream decodes past its declared block"
                ));
            }
            break;
        }
        let result = decoder.decode_bytes(rest, &mut decoded[filled..]);
        let status = result
            .status
            .map_err(|error| format!("the {kind} LZW stream is invalid: {error}"))?;
        filled += result.consumed_out;
        rest = &rest[result.consumed_in..];
        match status {
            LzwStatus::Done => break,
            LzwStatus::Ok => {
                if result.consumed_in == 0 && result.consumed_out == 0 {
                    break;
                }
            }
            LzwStatus::NoProgress => {
                if !rest.is_empty() {
                    return Err(format!("the {kind} LZW stream stalls mid-block"));
                }
                break;
            }
        }
    }
    decoded.truncate(filled);
    Ok(decoded)
}

#[cfg(not(feature = "lzw"))]
pub(crate) fn decode(_input: &[u8], _expected: usize, _kind: &str) -> Result<Vec<u8>, String> {
    Err("the lzw feature is not compiled".to_string())
}
