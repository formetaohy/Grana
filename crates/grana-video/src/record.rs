use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::{self, JoinHandle};

use grana_exec::{Pipe, Sender};

use crate::encoder::Encoder;
use crate::error::Error;
use crate::format::Format;
use crate::movie::{Codec, Movie};

const CAPACITY: usize = 8;

enum Message {
    Frame(Vec<u8>),
    Finish,
}

enum Compressor {
    Lossy(Box<Encoder>),
    Lossless,
}

struct Clip {
    movie: Movie,
    compressor: Compressor,
}

impl Clip {
    fn push(&mut self, rgba: &[u8]) -> Result<(), Error> {
        match &mut self.compressor {
            Compressor::Lossy(encoder) => {
                let sample = encoder.encode(rgba)?;
                self.movie.sample(&sample.bytes, sample.key)
            }
            Compressor::Lossless => self
                .movie
                .sample(&png_frame(self.movie.size(), rgba)?, true),
        }
    }

    fn finish(self) -> Result<(), Error> {
        match self.compressor {
            Compressor::Lossy(encoder) => {
                let (sps, pps) = encoder.parameter_sets()?;
                self.movie.finish(Codec::H264 {
                    sps: sps.to_vec(),
                    pps: pps.to_vec(),
                })
            }
            Compressor::Lossless => self.movie.finish(Codec::Png),
        }
    }
}

pub struct Recorder {
    size: [u32; 2],
    sender: Option<Sender<Message>>,
    worker: Option<JoinHandle<Result<(), Error>>>,
    aborted: Arc<AtomicBool>,
}

impl Recorder {
    pub fn start(path: &Path, size: [u32; 2], fps: u32, transparent: bool) -> Result<Self, Error> {
        if u16::try_from(size[0]).is_err() || u16::try_from(size[1]).is_err() {
            return Err(Error::Size { size });
        }
        let format = Format::required(path, transparent)?;
        let compressor = match format {
            Format::Png => {
                if size[0] == 0 || size[1] == 0 {
                    return Err(Error::Size { size });
                }
                Compressor::Lossless
            }
            Format::H264 => Compressor::Lossy(Box::new(Encoder::new(size, fps)?)),
        };
        let clip = Clip {
            movie: Movie::create(path, size, fps, format)?,
            compressor,
        };
        let aborted = Arc::new(AtomicBool::new(false));
        let (sender, frames) = Pipe::new(CAPACITY);
        let worker = {
            let aborted = Arc::clone(&aborted);
            thread::Builder::new()
                .name("grana.movie".to_string())
                .spawn(move || encode(clip, &frames, &aborted))
                .map_err(|error| Error::Encode(error.to_string()))?
        };
        Ok(Self {
            size,
            sender: Some(sender),
            worker: Some(worker),
            aborted,
        })
    }

    pub fn push(&mut self, rgba: Vec<u8>) -> Result<(), Error> {
        assert_eq!(
            rgba.len(),
            (self.size[0] * self.size[1] * 4) as usize,
            "a movie frame covers its size"
        );
        let Some(sender) = self.sender.as_ref() else {
            return Err(Error::Stopped);
        };
        sender
            .send(Message::Frame(rgba))
            .then_some(())
            .ok_or(Error::Stopped)
    }

    pub fn finish(mut self) -> Result<(), Error> {
        let stopped = self.stop();
        let joined = self.join();
        joined.and(stopped)
    }

    pub fn abort(mut self) {
        self.aborted.store(true, Ordering::Relaxed);
        self.sender.take();
        let _ = self.join();
    }

    fn stop(&mut self) -> Result<(), Error> {
        let Some(sender) = self.sender.take() else {
            return Ok(());
        };
        sender
            .send(Message::Finish)
            .then_some(())
            .ok_or(Error::Stopped)
    }

    fn join(&mut self) -> Result<(), Error> {
        let Some(worker) = self.worker.take() else {
            return Ok(());
        };
        worker.join().map_err(|payload| {
            let detail = payload
                .downcast_ref::<&str>()
                .map(|text| text.to_string())
                .or_else(|| payload.downcast_ref::<String>().cloned())
                .unwrap_or_else(|| "an unknown panic".to_string());
            Error::Encode(format!("the movie encoder panicked: {detail}"))
        })?
    }
}

impl Drop for Recorder {
    fn drop(&mut self) {
        self.aborted.store(true, Ordering::Relaxed);
        self.sender.take();
        let _ = self.join();
    }
}

fn encode(mut clip: Clip, frames: &Pipe<Message>, aborted: &AtomicBool) -> Result<(), Error> {
    while let Some(message) = frames.receive() {
        if aborted.load(Ordering::Relaxed) {
            return Ok(());
        }
        match message {
            Message::Frame(rgba) => clip.push(&rgba)?,
            Message::Finish => return clip.finish(),
        }
    }
    Ok(())
}

fn png_frame(size: [u32; 2], rgba: &[u8]) -> Result<Vec<u8>, Error> {
    let mut bytes = Vec::new();
    let mut encoder = png::Encoder::new(&mut bytes, size[0], size[1]);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    encoder.set_source_srgb(png::SrgbRenderingIntent::Perceptual);
    grana_raster::configure_png(&mut encoder);
    let mut writer = encoder
        .write_header()
        .map_err(|error| Error::Encode(error.to_string()))?;
    writer
        .write_image_data(rgba)
        .map_err(|error| Error::Encode(error.to_string()))?;
    writer
        .finish()
        .map_err(|error| Error::Encode(error.to_string()))?;
    Ok(bytes)
}
