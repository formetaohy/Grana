use weezl::BitOrder;
use weezl::decode::Decoder;

pub(crate) fn decode(input: &[u8], expected: usize, kind: &str) -> Result<Vec<u8>, String> {
    use weezl::LzwStatus;
    let mut decoder = Decoder::with_tiff_size_switch(BitOrder::Msb, 8);
    let mut decoded = Vec::with_capacity(expected);
    let mut chunk = [0u8; 8192];
    let mut rest = input;
    loop {
        let result = decoder.decode_bytes(rest, &mut chunk);
        let status = result
            .status
            .map_err(|error| format!("the {kind} LZW stream is invalid: {error}"))?;
        decoded.extend_from_slice(&chunk[..result.consumed_out]);
        if decoded.len() > expected {
            return Err(format!(
                "the {kind} LZW stream decodes past its declared block"
            ));
        }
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
    Ok(decoded)
}
