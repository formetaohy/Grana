pub(crate) struct Decoded {
    pub width: u32,
    pub height: u32,
    pub components: u32,
    pub bit_depth: u8,
    pub sample_bytes: usize,
    pub data: Vec<u8>,
}

#[cfg(feature = "jpeg2000")]
pub(crate) fn decode(input: &[u8]) -> Result<Decoded, String> {
    let image = dicom_toolkit_jpeg2000::Image::new(
        input,
        &dicom_toolkit_jpeg2000::DecodeSettings::default(),
    )
    .map_err(|error| error.to_string())?;
    let raw = image.decode_native().map_err(|error| error.to_string())?;
    Ok(Decoded {
        width: raw.width,
        height: raw.height,
        components: u32::from(raw.num_components),
        bit_depth: raw.bit_depth,
        sample_bytes: usize::from(raw.bytes_per_sample),
        data: raw.data,
    })
}

#[cfg(not(feature = "jpeg2000"))]
pub(crate) fn decode(_input: &[u8]) -> Result<Decoded, String> {
    Err("the jpeg2000 feature is not compiled".to_string())
}
