mod bitrate;
mod decode;
mod encoder;
mod error;
mod format;
mod frames;
mod metadata;
mod movie;
mod record;
mod recovery;
mod sequence;
mod yuv;

pub use decode::{DecodedFrame, decode_frames};
pub use error::Error;
pub use format::Format;
pub use frames::{MovieFrames, MovieSpec, MovieStart, encode_rgba_png, encode_rgba_png_with_text};
pub use metadata::{MovieMetadata, read as read_movie_metadata};
pub use record::Recorder;
pub use recovery::{Recovery, diagnose_movie, diagnose_sequence};
pub use sequence::{Sequence, Start};

#[derive(Clone, Copy, Debug, Default)]
pub struct Timing {
    pub encode_ms: f64,
    pub write_ms: f64,
    pub chunks: usize,
}

impl Timing {
    pub fn add(&mut self, other: Self) {
        self.encode_ms += other.encode_ms;
        self.write_ms += other.write_ms;
        self.chunks += other.chunks;
    }
}
