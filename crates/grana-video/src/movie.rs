use std::fs::File;
use std::io::{BufWriter, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use crate::error::Error;
use crate::format::Format;
use crate::metadata::MovieMetadata;

const MOVIE_TIMESCALE: u32 = 1000;
const XMP_UUID: [u8; 16] = [
    0xbe, 0x7a, 0xcf, 0xcb, 0x97, 0xa9, 0x42, 0xe8, 0x9c, 0x71, 0x99, 0x94, 0x91, 0xe3, 0xaf, 0xac,
];
const MATRIX: [u32; 9] = [0x0001_0000, 0, 0, 0, 0x0001_0000, 0, 0, 0, 0x4000_0000];
const RESOLUTION: u32 = 0x0048_0000;
const UNKNOWN_LANGUAGE: u16 = 0x55c4;
const HIGH_PROFILES: [u8; 4] = [100, 110, 122, 144];
const AVC_DEPTH: u16 = 0x0018;
const PNG_DEPTH: u16 = 0x0020;
const QUICKTIME: [u8; 4] = *b"qt  ";
const MEDIA_BOX_HEADER: [u8; 8] = [0, 0, 0, 0, b'm', b'd', b'a', b't'];
const MEDIA_BOX_PAYLOAD_LIMIT: u64 = u32::MAX as u64 - 8;

pub(crate) enum Codec {
    H264 { sps: Vec<u8>, pps: Vec<u8> },
    Png,
}

impl Codec {
    fn format(&self) -> Format {
        match self {
            Self::H264 { .. } => Format::H264,
            Self::Png => Format::Png,
        }
    }
}

pub(crate) struct Movie {
    path: PathBuf,
    atomic: Option<grana_file::Atomic>,
    sink: BufWriter<File>,
    size: [u32; 2],
    fps: u32,
    samples: Vec<u32>,
    keys: Vec<u32>,
    chunks: Vec<Chunk>,
    media: Option<MediaBox>,
    format: Format,
    metadata: Option<MovieMetadata>,
}

struct Chunk {
    offset: u64,
    samples: u32,
}

struct MediaBox {
    header: u64,
    bytes: u64,
    samples: u32,
}

impl MediaBox {
    fn admits(&self, length: u32) -> bool {
        self.bytes + u64::from(length) <= MEDIA_BOX_PAYLOAD_LIMIT
    }

    fn size(&self) -> Result<u32, Error> {
        u32::try_from(self.bytes + 8)
            .map_err(|_| Error::Encode("a media box outgrew its four byte size".to_string()))
    }
}

impl Movie {
    pub(crate) fn create(
        path: &Path,
        size: [u32; 2],
        fps: u32,
        format: Format,
        metadata: Option<MovieMetadata>,
    ) -> Result<Self, Error> {
        if u16::try_from(size[0]).is_err() || u16::try_from(size[1]).is_err() {
            return Err(Error::Size { size });
        }
        let atomic = grana_file::Atomic::file(path).map_err(|error| Error::Write {
            path: path.to_path_buf(),
            detail: error.to_string(),
        })?;
        let temporary = atomic.staging().to_path_buf();
        let file = File::create(&temporary).map_err(|error| Error::Write {
            path: temporary.clone(),
            detail: error.to_string(),
        })?;
        let mut sink = BufWriter::new(file);
        write(&mut sink, &temporary, &ftyp(format))?;
        Ok(Self {
            path: path.to_path_buf(),
            atomic: Some(atomic),
            sink,
            size,
            fps,
            samples: Vec::new(),
            keys: Vec::new(),
            chunks: Vec::new(),
            media: None,
            format,
            metadata,
        })
    }

    pub(crate) fn size(&self) -> [u32; 2] {
        self.size
    }

    pub(crate) fn sample(&mut self, bytes: &[u8], key: bool) -> Result<(), Error> {
        let length = sample_length(bytes.len())?;
        if !self
            .media
            .as_ref()
            .is_some_and(|media| media.admits(length))
        {
            self.open_media()?;
        }
        let temporary = self.staging();
        write(&mut self.sink, &temporary, bytes)?;
        self.samples.push(length);
        if key {
            self.keys.push(self.samples.len() as u32);
        }
        let media = self.media.as_mut().expect("a media box is open");
        media.bytes += u64::from(length);
        media.samples += 1;
        Ok(())
    }

    pub(crate) fn finish(mut self, codec: Codec) -> Result<(), Error> {
        assert_eq!(
            codec.format(),
            self.format,
            "a movie carries the container of its codec"
        );
        self.close_media()?;
        let moov = self.moov(&codec);
        let temporary = self.staging();
        let fault = |error: std::io::Error| Error::Write {
            path: temporary.clone(),
            detail: error.to_string(),
        };
        self.sink.seek(SeekFrom::End(0)).map_err(fault)?;
        self.sink.write_all(&moov).map_err(fault)?;
        if self.format == Format::H264
            && let Some(metadata) = &self.metadata
        {
            let xmp = xmp_uuid(metadata)?;
            self.sink.write_all(&xmp).map_err(fault)?;
        }
        self.sink.flush().map_err(fault)?;
        self.atomic
            .take()
            .expect("the movie is open")
            .commit()
            .map_err(|error| Error::Write {
                path: self.path.clone(),
                detail: error.to_string(),
            })
    }

    fn staging(&self) -> PathBuf {
        self.atomic
            .as_ref()
            .expect("the movie is open")
            .staging()
            .to_path_buf()
    }

    fn open_media(&mut self) -> Result<(), Error> {
        self.close_media()?;
        let temporary = self.staging();
        let fault = |error: std::io::Error| Error::Write {
            path: temporary.clone(),
            detail: error.to_string(),
        };
        let header = self.sink.seek(SeekFrom::End(0)).map_err(fault)?;
        self.sink.write_all(&MEDIA_BOX_HEADER).map_err(fault)?;
        self.media = Some(MediaBox {
            header,
            bytes: 0,
            samples: 0,
        });
        Ok(())
    }

    fn close_media(&mut self) -> Result<(), Error> {
        let Some(media) = self.media.take() else {
            return Ok(());
        };
        let temporary = self.staging();
        let fault = |error: std::io::Error| Error::Write {
            path: temporary.clone(),
            detail: error.to_string(),
        };
        let size = media.size()?;
        self.sink
            .seek(SeekFrom::Start(media.header))
            .map_err(fault)?;
        self.sink.write_all(&size.to_be_bytes()).map_err(fault)?;
        self.chunks.push(Chunk {
            offset: media.header + 8,
            samples: media.samples,
        });
        Ok(())
    }

    fn moov(&self, codec: &Codec) -> Vec<u8> {
        let frames = self.samples.len() as u32;
        let duration = ((u64::from(frames) * u64::from(MOVIE_TIMESCALE) + u64::from(self.fps) / 2)
            / u64::from(self.fps)) as u32;
        let mvhd = mvhd(duration);
        let tkhd = tkhd(self.size, duration);
        let mdhd = mdhd(self.fps, frames);
        let hdlr = hdlr();
        let vmhd = vmhd();
        let dinf = dinf();
        let stbl = self.stbl(codec);
        let minf = boxed(*b"minf", [vmhd, dinf, stbl].concat());
        let mdia = boxed(*b"mdia", [mdhd, hdlr, minf].concat());
        let trak = boxed(*b"trak", [tkhd, mdia].concat());
        let mut children = [mvhd, trak].concat();
        if let Some(metadata) = &self.metadata {
            children.extend_from_slice(&udta(metadata, self.format));
        }
        boxed(*b"moov", children)
    }

    fn stbl(&self, codec: &Codec) -> Vec<u8> {
        let entry = match codec {
            Codec::H264 { sps, pps } => video_entry(*b"avc1", AVC_DEPTH, self.size, avcc(sps, pps)),
            Codec::Png => video_entry(*b"png ", PNG_DEPTH, self.size, Vec::new()),
        };
        let mut stsd = Vec::new();
        push_u32(&mut stsd, 1);
        stsd.extend_from_slice(&entry);

        let mut stts = Vec::new();
        push_u32(&mut stts, 1);
        push_u32(&mut stts, self.samples.len() as u32);
        push_u32(&mut stts, 1);

        let runs = chunk_runs(&self.chunks);
        let mut stsc = Vec::new();
        push_u32(&mut stsc, runs.len() as u32);
        for (first, samples) in runs {
            push_u32(&mut stsc, first);
            push_u32(&mut stsc, samples);
            push_u32(&mut stsc, 1);
        }

        let mut stsz = Vec::new();
        push_u32(&mut stsz, 0);
        push_u32(&mut stsz, self.samples.len() as u32);
        for sample in &self.samples {
            push_u32(&mut stsz, *sample);
        }

        let mut stss = Vec::new();
        push_u32(&mut stss, self.keys.len() as u32);
        for key in &self.keys {
            push_u32(&mut stss, *key);
        }

        boxed(
            *b"stbl",
            [
                full_box(*b"stsd", 0, 0, stsd),
                full_box(*b"stts", 0, 0, stts),
                full_box(*b"stsc", 0, 0, stsc),
                full_box(*b"stsz", 0, 0, stsz),
                chunk_offsets(&self.chunks),
                full_box(*b"stss", 0, 0, stss),
            ]
            .concat(),
        )
    }
}

fn sample_length(bytes: usize) -> Result<u32, Error> {
    u32::try_from(bytes)
        .ok()
        .filter(|length| u64::from(*length) <= MEDIA_BOX_PAYLOAD_LIMIT)
        .ok_or_else(|| Error::Encode("an encoded sample outgrew a media box".to_string()))
}

fn chunk_runs(chunks: &[Chunk]) -> Vec<(u32, u32)> {
    let mut runs: Vec<(u32, u32)> = Vec::new();
    for (index, chunk) in chunks.iter().enumerate() {
        let repeated = runs
            .last()
            .is_some_and(|(_, samples)| *samples == chunk.samples);
        if !repeated {
            runs.push((index as u32 + 1, chunk.samples));
        }
    }
    runs
}

fn chunk_offsets(chunks: &[Chunk]) -> Vec<u8> {
    let narrow: Option<Vec<u32>> = chunks
        .iter()
        .map(|chunk| u32::try_from(chunk.offset).ok())
        .collect();
    match narrow {
        Some(offsets) => {
            let mut stco = Vec::new();
            push_u32(&mut stco, offsets.len() as u32);
            for offset in offsets {
                push_u32(&mut stco, offset);
            }
            full_box(*b"stco", 0, 0, stco)
        }
        None => {
            let mut co64 = Vec::new();
            push_u32(&mut co64, chunks.len() as u32);
            for chunk in chunks {
                push_u64(&mut co64, chunk.offset);
            }
            full_box(*b"co64", 0, 0, co64)
        }
    }
}

fn mvhd(duration: u32) -> Vec<u8> {
    let mut payload = Vec::new();
    push_u32(&mut payload, 0);
    push_u32(&mut payload, 0);
    push_u32(&mut payload, MOVIE_TIMESCALE);
    push_u32(&mut payload, duration);
    push_u32(&mut payload, 0x0001_0000);
    push_u16(&mut payload, 0x0100);
    push_u16(&mut payload, 0);
    push_u32(&mut payload, 0);
    push_u32(&mut payload, 0);
    for value in MATRIX {
        push_u32(&mut payload, value);
    }
    for _ in 0..6 {
        push_u32(&mut payload, 0);
    }
    push_u32(&mut payload, 2);
    full_box(*b"mvhd", 0, 0, payload)
}

fn tkhd(size: [u32; 2], duration: u32) -> Vec<u8> {
    let mut payload = Vec::new();
    push_u32(&mut payload, 0);
    push_u32(&mut payload, 0);
    push_u32(&mut payload, 1);
    push_u32(&mut payload, 0);
    push_u32(&mut payload, duration);
    push_u32(&mut payload, 0);
    push_u32(&mut payload, 0);
    push_u16(&mut payload, 0);
    push_u16(&mut payload, 0);
    push_u16(&mut payload, 0);
    push_u16(&mut payload, 0);
    for value in MATRIX {
        push_u32(&mut payload, value);
    }
    push_u32(&mut payload, size[0] << 16);
    push_u32(&mut payload, size[1] << 16);
    full_box(*b"tkhd", 0, 3, payload)
}

fn mdhd(fps: u32, frames: u32) -> Vec<u8> {
    let mut payload = Vec::new();
    push_u32(&mut payload, 0);
    push_u32(&mut payload, 0);
    push_u32(&mut payload, fps);
    push_u32(&mut payload, frames);
    push_u16(&mut payload, UNKNOWN_LANGUAGE);
    push_u16(&mut payload, 0);
    full_box(*b"mdhd", 0, 0, payload)
}

fn hdlr() -> Vec<u8> {
    let mut payload = Vec::new();
    push_u32(&mut payload, 0);
    payload.extend_from_slice(b"vide");
    for _ in 0..3 {
        push_u32(&mut payload, 0);
    }
    payload.extend_from_slice(b"VideoHandler\0");
    full_box(*b"hdlr", 0, 0, payload)
}

fn vmhd() -> Vec<u8> {
    let mut payload = Vec::new();
    push_u16(&mut payload, 0);
    push_u16(&mut payload, 0);
    push_u16(&mut payload, 0);
    push_u16(&mut payload, 0);
    full_box(*b"vmhd", 0, 1, payload)
}

fn dinf() -> Vec<u8> {
    let mut dref = Vec::new();
    push_u32(&mut dref, 1);
    dref.extend_from_slice(&full_box(*b"url ", 0, 1, Vec::new()));
    boxed(*b"dinf", full_box(*b"dref", 0, 0, dref))
}

fn udta(metadata: &MovieMetadata, format: Format) -> Vec<u8> {
    let items = metadata.items();
    let mut keys_payload = Vec::new();
    push_u32(&mut keys_payload, items.len() as u32);
    for (key, _) in &items {
        let length =
            u32::try_from(8 + key.len()).expect("a QuickTime metadata key fits four bytes");
        push_u32(&mut keys_payload, length);
        keys_payload.extend_from_slice(b"mdta");
        keys_payload.extend_from_slice(key.as_bytes());
    }
    let keys = full_box(*b"keys", 0, 0, keys_payload);
    let mut ilst_payload = Vec::new();
    for (index, (_, value)) in items.iter().enumerate() {
        let mut data = Vec::new();
        push_u32(&mut data, 1);
        push_u32(&mut data, 0);
        data.extend_from_slice(value.as_bytes());
        let item = boxed((index as u32 + 1).to_be_bytes(), boxed(*b"data", data));
        ilst_payload.extend_from_slice(&item);
    }
    let ilst = boxed(*b"ilst", ilst_payload);
    let meta = full_box(*b"meta", 0, 0, [metadata_handler(), keys, ilst].concat());
    let mut children = meta;
    if format == Format::Png {
        children.extend_from_slice(&boxed(*b"XMP_", metadata.xmp()));
    }
    boxed(*b"udta", children)
}

fn metadata_handler() -> Vec<u8> {
    let mut handler = Vec::new();
    push_u32(&mut handler, 0);
    handler.extend_from_slice(b"mdta");
    for _ in 0..3 {
        push_u32(&mut handler, 0);
    }
    handler.extend_from_slice(b"\0");
    full_box(*b"hdlr", 0, 0, handler)
}

fn xmp_uuid(metadata: &MovieMetadata) -> Result<Vec<u8>, Error> {
    let xmp = metadata.xmp();
    let total = 8usize
        .checked_add(XMP_UUID.len())
        .and_then(|length| length.checked_add(xmp.len()))
        .and_then(|length| u32::try_from(length).ok())
        .ok_or_else(|| Error::Encode("the XMP metadata packet outgrew its box".to_string()))?;
    let mut out = Vec::with_capacity(total as usize);
    push_u32(&mut out, total);
    out.extend_from_slice(b"uuid");
    out.extend_from_slice(&XMP_UUID);
    out.extend_from_slice(&xmp);
    Ok(out)
}

fn video_entry(kind: [u8; 4], depth: u16, size: [u32; 2], children: Vec<u8>) -> Vec<u8> {
    let mut payload = Vec::new();
    payload.extend_from_slice(&[0; 6]);
    push_u16(&mut payload, 1);
    push_u16(&mut payload, 0);
    push_u16(&mut payload, 0);
    for _ in 0..3 {
        push_u32(&mut payload, 0);
    }
    push_u16(&mut payload, size[0] as u16);
    push_u16(&mut payload, size[1] as u16);
    push_u32(&mut payload, RESOLUTION);
    push_u32(&mut payload, RESOLUTION);
    push_u32(&mut payload, 0);
    push_u16(&mut payload, 1);
    payload.extend_from_slice(&[0; 32]);
    push_u16(&mut payload, depth);
    push_u16(&mut payload, 0xffff);
    payload.extend_from_slice(&children);
    boxed(kind, payload)
}

fn avcc(sps: &[u8], pps: &[u8]) -> Vec<u8> {
    assert!(
        sps.len() >= 4 && sps.len() <= usize::from(u16::MAX),
        "a sequence parameter set carries a profile and a length"
    );
    assert!(
        !pps.is_empty() && pps.len() <= usize::from(u16::MAX),
        "a picture parameter set carries a length"
    );
    let mut payload = vec![1, sps[1], sps[2], sps[3], 0xff, 0xe1];
    push_u16(&mut payload, sps.len() as u16);
    payload.extend_from_slice(sps);
    payload.push(1);
    push_u16(&mut payload, pps.len() as u16);
    payload.extend_from_slice(pps);
    if HIGH_PROFILES.contains(&sps[1]) {
        payload.push(0xfd);
        payload.push(0xf8);
        payload.push(0xf8);
        payload.push(0);
    }
    boxed(*b"avcC", payload)
}

fn ftyp(format: Format) -> Vec<u8> {
    let mut payload = Vec::new();
    match format {
        Format::Png => {
            payload.extend_from_slice(&QUICKTIME);
            push_u32(&mut payload, 512);
            payload.extend_from_slice(&QUICKTIME);
        }
        Format::H264 => {
            payload.extend_from_slice(b"isom");
            push_u32(&mut payload, 512);
            for brand in [b"isom", b"iso2", b"avc1", b"mp41"] {
                payload.extend_from_slice(brand);
            }
        }
    }
    boxed(*b"ftyp", payload)
}

fn boxed(kind: [u8; 4], payload: Vec<u8>) -> Vec<u8> {
    let total = payload.len() + 8;
    if total <= u32::MAX as usize {
        let mut out = Vec::with_capacity(total);
        out.extend_from_slice(&(total as u32).to_be_bytes());
        out.extend_from_slice(&kind);
        out.extend_from_slice(&payload);
        out
    } else {
        let mut out = Vec::with_capacity(payload.len() + 16);
        out.extend_from_slice(&1u32.to_be_bytes());
        out.extend_from_slice(&kind);
        out.extend_from_slice(&((payload.len() + 16) as u64).to_be_bytes());
        out.extend_from_slice(&payload);
        out
    }
}

fn full_box(kind: [u8; 4], version: u8, flags: u32, payload: Vec<u8>) -> Vec<u8> {
    let mut body = Vec::with_capacity(payload.len() + 4);
    body.push(version);
    body.extend_from_slice(&flags.to_be_bytes()[1..]);
    body.extend_from_slice(&payload);
    boxed(kind, body)
}

fn push_u16(out: &mut Vec<u8>, value: u16) {
    out.extend_from_slice(&value.to_be_bytes());
}

fn push_u32(out: &mut Vec<u8>, value: u32) {
    out.extend_from_slice(&value.to_be_bytes());
}

fn push_u64(out: &mut Vec<u8>, value: u64) {
    out.extend_from_slice(&value.to_be_bytes());
}

fn write(sink: &mut BufWriter<File>, path: &Path, bytes: &[u8]) -> Result<(), Error> {
    sink.write_all(bytes).map_err(|error| Error::Write {
        path: path.to_path_buf(),
        detail: error.to_string(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn boxes(bytes: &[u8]) -> Vec<([u8; 4], &[u8])> {
        let mut found = Vec::new();
        let mut offset = 0usize;
        while offset + 8 <= bytes.len() {
            let size = u32::from_be_bytes(bytes[offset..offset + 4].try_into().unwrap()) as usize;
            let kind: [u8; 4] = bytes[offset + 4..offset + 8].try_into().unwrap();
            let end = offset + size;
            if size < 8 || end > bytes.len() {
                break;
            }
            found.push((kind, &bytes[offset + 8..end]));
            offset = end;
        }
        found
    }

    #[test]
    fn movie_writes_quicktime_and_xmp_metadata() {
        let base = std::env::temp_dir().join(format!("grana-video-meta-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let metadata = MovieMetadata::new(
            Some("sample <title>".to_string()),
            Some("convention=neurological; view=slice".to_string()),
        );
        let path = base.join("movie.mp4");
        let mut movie =
            Movie::create(&path, [2, 2], 1, Format::H264, Some(metadata.clone())).unwrap();
        movie.sample(b"sample", true).unwrap();
        movie
            .finish(Codec::H264 {
                sps: vec![0x67, 0x42, 0x00, 0x1e],
                pps: vec![0x68, 0xce],
            })
            .unwrap();
        let bytes = std::fs::read(&path).unwrap();
        assert_eq!(crate::read_movie_metadata(&bytes).unwrap(), metadata);
        let top = boxes(&bytes);
        let uuid = top
            .iter()
            .find(|(kind, payload)| *kind == *b"uuid" && payload.starts_with(&XMP_UUID))
            .expect("the mp4 carries an Adobe XMP uuid box");
        let xmp = String::from_utf8_lossy(&uuid.1[16..]);
        assert!(xmp.starts_with("<?xpacket begin="));
        assert!(xmp.contains("sample &lt;title&gt;"));
        assert!(xmp.contains("convention=neurological; view=slice"));
        assert!(xmp.contains(MovieMetadata::software()));
        let moov = top.iter().find(|(kind, _)| *kind == *b"moov").unwrap();
        let children = boxes(moov.1);
        let udta = children.iter().find(|(kind, _)| *kind == *b"udta").unwrap();
        let udta_children = boxes(udta.1);
        let meta = udta_children
            .iter()
            .find(|(kind, _)| *kind == *b"meta")
            .unwrap();
        let meta_children = boxes(&meta.1[4..]);
        let keys = meta_children
            .iter()
            .find(|(kind, _)| *kind == *b"keys")
            .unwrap();
        let keys_text = String::from_utf8_lossy(keys.1);
        assert!(keys_text.contains("com.apple.quicktime.title"));
        assert!(keys_text.contains("com.apple.quicktime.comment"));
        assert!(keys_text.contains("com.apple.quicktime.software"));

        let mov = base.join("movie.mov");
        let mut movie =
            Movie::create(&mov, [2, 2], 1, Format::Png, Some(metadata.clone())).unwrap();
        movie.sample(b"sample", true).unwrap();
        movie.finish(Codec::Png).unwrap();
        let bytes = std::fs::read(&mov).unwrap();
        assert_eq!(crate::read_movie_metadata(&bytes).unwrap(), metadata);
        let top = boxes(&bytes);
        assert!(
            !top.iter()
                .any(|(kind, payload)| *kind == *b"uuid" && payload.starts_with(&XMP_UUID))
        );
        let moov = top.iter().find(|(kind, _)| *kind == *b"moov").unwrap();
        let udta = boxes(moov.1)
            .into_iter()
            .find(|(kind, _)| *kind == *b"udta")
            .unwrap();
        let xmp = boxes(udta.1)
            .into_iter()
            .find(|(kind, _)| *kind == *b"XMP_")
            .unwrap();
        assert!(String::from_utf8_lossy(xmp.1).starts_with("<?xpacket begin="));
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn movie_preserves_per_frame_orientations() {
        let base =
            std::env::temp_dir().join(format!("grana-video-frames-meta-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let frames = vec![
            "convention=neurological; view=slice; right=L".to_string(),
            "convention=neurological; view=volume; right=R".to_string(),
        ];
        let metadata = MovieMetadata::per_frame(Some("animated".to_string()), frames.clone());
        assert_eq!(metadata.frame_orientations(), frames.as_slice());
        assert_eq!(metadata.orientation_for(1), Some(frames[1].as_str()));
        let mp4 = base.join("animated.mp4");
        let mut movie =
            Movie::create(&mp4, [2, 2], 1, Format::H264, Some(metadata.clone())).unwrap();
        movie.sample(b"first", true).unwrap();
        movie.sample(b"second", false).unwrap();
        movie
            .finish(Codec::H264 {
                sps: vec![0x67, 0x42, 0x00, 0x1e],
                pps: vec![0x68, 0xce],
            })
            .unwrap();
        let bytes = std::fs::read(&mp4).unwrap();
        assert_eq!(crate::read_movie_metadata(&bytes).unwrap(), metadata);
        let text = String::from_utf8_lossy(&bytes);
        assert!(text.contains("org.grana.orientation.frames"));
        assert!(text.contains("<grana:orientationFrames>"));
        let mov = base.join("animated.mov");
        let mut movie = Movie::create(&mov, [2, 2], 1, Format::Png, Some(metadata)).unwrap();
        movie.sample(b"first", true).unwrap();
        movie.sample(b"second", true).unwrap();
        movie.finish(Codec::Png).unwrap();
        let bytes = std::fs::read(&mov).unwrap();
        let parsed = crate::read_movie_metadata(&bytes).unwrap();
        assert_eq!(parsed.frame_orientations(), frames.as_slice());
        let top = boxes(&bytes);
        let moov = top.iter().find(|(kind, _)| *kind == *b"moov").unwrap();
        let udta = boxes(moov.1)
            .into_iter()
            .find(|(kind, _)| *kind == *b"udta")
            .unwrap();
        let xmp = boxes(udta.1)
            .into_iter()
            .find(|(kind, _)| *kind == *b"XMP_")
            .unwrap();
        let xmp = String::from_utf8_lossy(xmp.1);
        assert!(xmp.contains("<grana:orientationFrames>"));
        assert!(xmp.contains(&frames[0]));
        assert!(xmp.contains(&frames[1]));
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn movie_metadata_reports_missing_and_damaged_packets() {
        let missing = crate::read_movie_metadata(&[]).unwrap_err();
        assert!(missing.contains("carries no grana metadata"), "{missing}");
        let base =
            std::env::temp_dir().join(format!("grana-video-damaged-meta-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let metadata = MovieMetadata::new(
            Some("sample".to_string()),
            Some("convention=neurological; view=slice".to_string()),
        );
        let path = base.join("movie.mp4");
        let mut movie = Movie::create(&path, [2, 2], 1, Format::H264, Some(metadata)).unwrap();
        movie.sample(b"sample", true).unwrap();
        movie
            .finish(Codec::H264 {
                sps: vec![0x67, 0x42, 0x00, 0x1e],
                pps: vec![0x68, 0xce],
            })
            .unwrap();
        let valid = std::fs::read(&path).unwrap();
        let truncated = crate::read_movie_metadata(&valid[..valid.len() / 2]).unwrap_err();
        assert!(truncated.contains("damaged"), "{truncated}");
        let mov = base.join("movie.mov");
        let mut movie = Movie::create(
            &mov,
            [2, 2],
            1,
            Format::Png,
            Some(MovieMetadata::new(
                Some("sample".to_string()),
                Some("convention=neurological; view=slice".to_string()),
            )),
        )
        .unwrap();
        movie.sample(b"sample", true).unwrap();
        movie.finish(Codec::Png).unwrap();
        let mut broken_keys = std::fs::read(&mov).unwrap();
        let keys = broken_keys
            .windows(4)
            .position(|window| window == b"keys")
            .expect("the movie carries a keys box");
        broken_keys[keys + 8..keys + 12].copy_from_slice(&u32::MAX.to_be_bytes());
        let damaged = crate::read_movie_metadata(&broken_keys).unwrap_err();
        assert!(
            damaged.contains("keys box") || damaged.contains("metadata"),
            "{damaged}"
        );
        let mut broken_xmp = valid.clone();
        let xmp = broken_xmp
            .windows(XMP_UUID.len())
            .position(|window| window == XMP_UUID)
            .expect("the movie carries an XMP uuid box");
        broken_xmp[xmp + XMP_UUID.len()..xmp + XMP_UUID.len() + 4].copy_from_slice(b"junk");
        let damaged = crate::read_movie_metadata(&broken_xmp).unwrap_err();
        assert!(damaged.contains("XMP"), "{damaged}");
        let _ = std::fs::remove_dir_all(&base);
    }

    fn tool_available(name: &str, version_flag: &str) -> bool {
        std::process::Command::new(name)
            .arg(version_flag)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .is_ok_and(|status| status.success())
    }

    #[test]
    fn movie_metadata_is_exposed_to_external_tools() {
        let base =
            std::env::temp_dir().join(format!("grana-video-tools-meta-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let metadata = MovieMetadata::new(
            Some("sample <title>".to_string()),
            Some("convention=neurological; view=slice".to_string()),
        );
        let mp4 = base.join("movie.mp4");
        let mut movie = Movie::create(&mp4, [2, 2], 1, Format::H264, Some(metadata)).unwrap();
        movie.sample(b"sample", true).unwrap();
        movie
            .finish(Codec::H264 {
                sps: vec![0x67, 0x42, 0x00, 0x1e],
                pps: vec![0x68, 0xce],
            })
            .unwrap();
        let frames = vec![
            "convention=neurological; view=slice; right=L".to_string(),
            "convention=neurological; view=volume; right=R".to_string(),
        ];
        let animated = MovieMetadata::per_frame(Some("animated".to_string()), frames.clone());
        let mov = base.join("animated.mov");
        let mut movie = Movie::create(&mov, [2, 2], 1, Format::Png, Some(animated)).unwrap();
        movie.sample(b"first", true).unwrap();
        movie.sample(b"second", true).unwrap();
        movie.finish(Codec::Png).unwrap();
        if tool_available("ffprobe", "-version") {
            let output = std::process::Command::new("ffprobe")
                .args([
                    "-v",
                    "error",
                    "-show_entries",
                    "format_tags",
                    "-of",
                    "default=noprint_wrappers=1",
                ])
                .arg(&mp4)
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "ffprobe rejected the movie: {}",
                String::from_utf8_lossy(&output.stderr)
            );
            let text = String::from_utf8_lossy(&output.stdout);
            assert!(
                text.contains("sample <title>") || text.contains("sample &lt;title&gt;"),
                "ffprobe did not expose the QuickTime title: {text}"
            );
            assert!(
                text.contains("convention=neurological"),
                "ffprobe did not expose the QuickTime comment: {text}"
            );
            for file in [&mp4, &mov] {
                let output = std::process::Command::new("ffprobe")
                    .args([
                        "-v",
                        "error",
                        "-export_xmp",
                        "1",
                        "-show_entries",
                        "format_tags=xmp",
                        "-of",
                        "default=noprint_wrappers=1",
                    ])
                    .arg(file)
                    .output()
                    .unwrap();
                assert!(
                    output.status.success(),
                    "ffprobe rejected {}: {}",
                    file.display(),
                    String::from_utf8_lossy(&output.stderr)
                );
                let text = String::from_utf8_lossy(&output.stdout);
                assert!(
                    text.contains("orientationFrames") || text.contains("convention=neurological"),
                    "ffprobe did not export XMP for {}: {text}",
                    file.display()
                );
            }
        }
        if tool_available("exiftool", "-ver") {
            let output = std::process::Command::new("exiftool")
                .args(["-j"])
                .arg(&mp4)
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "exiftool rejected the movie: {}",
                String::from_utf8_lossy(&output.stderr)
            );
            let text = String::from_utf8_lossy(&output.stdout);
            assert!(text.contains("sample <title>"), "{text}");
            assert!(text.contains("convention=neurological"), "{text}");
            for file in [&mp4, &mov] {
                let output = std::process::Command::new("exiftool")
                    .args(["-b", "-XMP"])
                    .arg(file)
                    .output()
                    .unwrap();
                assert!(
                    output.status.success(),
                    "exiftool rejected {}: {}",
                    file.display(),
                    String::from_utf8_lossy(&output.stderr)
                );
                let text = String::from_utf8_lossy(&output.stdout);
                assert!(
                    text.contains("<grana:orientationFrames>"),
                    "exiftool did not extract the XMP frame mapping for {}: {text}",
                    file.display()
                );
                assert!(text.contains(&frames[0]));
                assert!(text.contains(&frames[1]));
            }
        }
        let _ = std::fs::remove_dir_all(&base);
    }
}
