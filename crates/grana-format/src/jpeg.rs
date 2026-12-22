#[cfg(feature = "jpeg")]
use std::io::Cursor;

pub(crate) struct Decoded {
    pub width: u16,
    pub height: u16,
    pub components: u8,
    pub pixels: Vec<u8>,
}

#[cfg(feature = "jpeg")]
pub(crate) fn decode(input: &[u8], kind: &str) -> Result<Decoded, String> {
    let mut decoder = zune_jpeg::JpegDecoder::new(Cursor::new(input));
    decoder
        .decode_headers()
        .map_err(|error| format!("the {kind} JPEG stream is invalid: {error}"))?;
    let info = decoder
        .info()
        .ok_or_else(|| format!("the {kind} JPEG stream carries no frame header"))?;
    if info.components == 1 {
        decoder.set_options(
            zune_jpeg::zune_core::options::DecoderOptions::default()
                .jpeg_set_out_colorspace(zune_jpeg::zune_core::colorspace::ColorSpace::Luma),
        );
    }
    let (width, height, components) = (info.width, info.height, info.components);
    let pixels = decoder
        .decode()
        .map_err(|error| format!("the {kind} JPEG stream is invalid: {error}"))?;
    Ok(Decoded {
        width,
        height,
        components,
        pixels,
    })
}

#[cfg(not(feature = "jpeg"))]
pub(crate) fn decode(_input: &[u8], _kind: &str) -> Result<Decoded, String> {
    Err("the jpeg feature is not compiled".to_string())
}
