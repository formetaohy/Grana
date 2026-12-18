use std::io::Read;

pub(crate) fn inflate(input: &[u8], expected: usize) -> Result<Vec<u8>, String> {
    let mut decoder = flate2::read::ZlibDecoder::new(input);
    let mut data = Vec::new();
    decoder
        .by_ref()
        .take(expected.saturating_add(1) as u64)
        .read_to_end(&mut data)
        .map_err(|error| error.to_string())?;
    if data.len() > expected {
        return Err(format!(
            "the zlib stream decodes past the {expected} bytes its geometry needs"
        ));
    }
    if data.len() != expected {
        return Err(format!(
            "the zlib stream decodes to {} bytes and its geometry needs {expected}",
            data.len()
        ));
    }
    Ok(data)
}

pub(crate) fn inflate_bounded(input: &[u8], limit: usize) -> Result<Vec<u8>, String> {
    let mut decoder = flate2::read::ZlibDecoder::new(input);
    let mut data = Vec::new();
    decoder
        .by_ref()
        .take(limit.saturating_add(1) as u64)
        .read_to_end(&mut data)
        .map_err(|error| error.to_string())?;
    if data.len() > limit {
        return Err(format!(
            "the zlib stream decodes past the {limit}-byte limit"
        ));
    }
    Ok(data)
}
