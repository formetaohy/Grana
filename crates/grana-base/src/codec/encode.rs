use std::io::{Read, Write};

use crate::sync::Cancel;

use crate::codec::FAULT_CANCELLED;

enum Sink<'a> {
    Blob(&'a mut Vec<u8>),
    Stream(&'a mut dyn Write),
}

pub struct Encoder<'a> {
    sink: Sink<'a>,
    cancel: Option<&'a Cancel>,
    report: Option<&'a mut dyn FnMut(usize)>,
    steps: usize,
    written: usize,
    limit: Option<usize>,
    limited: bool,
    fault: Option<String>,
}

impl<'a> Encoder<'a> {
    pub fn memory(bytes: &'a mut Vec<u8>) -> Self {
        Self {
            sink: Sink::Blob(bytes),
            cancel: None,
            report: None,
            steps: 0,
            written: 0,
            limit: None,
            limited: false,
            fault: None,
        }
    }

    pub fn writer(sink: &'a mut dyn Write) -> Self {
        Self {
            sink: Sink::Stream(sink),
            cancel: None,
            report: None,
            steps: 0,
            written: 0,
            limit: None,
            limited: false,
            fault: None,
        }
    }

    pub fn stream(
        sink: &'a mut dyn Write,
        cancel: &'a Cancel,
        report: &'a mut dyn FnMut(usize),
    ) -> Self {
        Self {
            sink: Sink::Stream(sink),
            cancel: Some(cancel),
            report: Some(report),
            steps: 0,
            written: 0,
            limit: None,
            limited: false,
            fault: None,
        }
    }

    pub fn bounded(mut self, limit: usize) -> Self {
        self.limit = Some(limit);
        self
    }

    pub fn limited(&self) -> bool {
        self.limited
    }

    pub fn len(&self) -> usize {
        self.written
    }

    pub fn steps(&self) -> usize {
        self.steps
    }

    pub fn is_empty(&self) -> bool {
        self.written == 0
    }

    pub fn fault(&self) -> Option<&str> {
        self.fault.as_deref()
    }

    pub fn fail(&mut self, detail: &str) {
        if self.fault.is_none() {
            self.fault = Some(detail.to_string());
        }
    }

    pub fn step(&mut self) {
        if self.fault.is_some() {
            return;
        }
        self.steps += 1;
        if let Some(report) = self.report.as_deref_mut() {
            report(self.steps);
        }
    }

    pub fn u8(&mut self, value: u8) {
        self.push(&[value]);
    }

    pub fn bool(&mut self, value: bool) {
        self.u8(u8::from(value));
    }

    pub fn u16(&mut self, value: u16) {
        self.push(&value.to_le_bytes());
    }

    pub fn u32(&mut self, value: u32) {
        self.push(&value.to_le_bytes());
    }

    pub fn i32(&mut self, value: i32) {
        self.push(&value.to_le_bytes());
    }

    pub fn u64(&mut self, value: u64) {
        self.push(&value.to_le_bytes());
    }

    pub fn f32(&mut self, value: f32) {
        self.push(&value.to_le_bytes());
    }

    pub fn f64(&mut self, value: f64) {
        self.push(&value.to_le_bytes());
    }

    pub fn count(&mut self, value: usize) {
        assert!(
            u32::try_from(value).is_ok(),
            "a binary array holds fewer than four billion entries"
        );
        self.u32(value as u32);
    }

    pub fn string(&mut self, value: &str) {
        self.count(value.len());
        self.push(value.as_bytes());
    }

    pub fn blob(&mut self, bytes: &[u8]) {
        self.count(bytes.len());
        self.push(bytes);
    }

    pub fn blob_from(&mut self, length: usize, source: &mut dyn Read) {
        self.count(length);
        let mut chunk = [0u8; 256 * 1024];
        let mut left = length;
        while left > 0 {
            if self.fault.is_some() {
                return;
            }
            let want = left.min(chunk.len());
            match source.read(&mut chunk[..want]) {
                Ok(0) => {
                    self.fault = Some("the binary source ended before its length".to_string());
                    return;
                }
                Ok(read) => {
                    self.push(&chunk[..read]);
                    left -= read;
                }
                Err(error) => {
                    self.fault = Some(error.to_string());
                    return;
                }
            }
        }
    }

    pub fn blob_from_writer(
        &mut self,
        length: usize,
        fill: &mut dyn FnMut(&mut dyn Write) -> std::io::Result<()>,
    ) {
        self.count(length);
        if self.fault.is_some() {
            return;
        }
        let mut sink = BlobSink {
            encoder: self,
            written: 0,
        };
        let outcome = fill(&mut sink);
        let written = sink.written;
        let encoder = sink.encoder;
        match outcome {
            Ok(()) if written == length => {}
            Ok(()) => encoder.fail("the binary source ended before its length"),
            Err(error) => encoder.fail(&error.to_string()),
        }
    }

    pub fn raw(&mut self, bytes: &[u8]) {
        self.push(bytes);
    }
}

struct BlobSink<'e, 'a> {
    encoder: &'e mut Encoder<'a>,
    written: usize,
}

impl Write for BlobSink<'_, '_> {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        if self.encoder.fault.is_some() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::WriteZero,
                "the binary sink is faulted",
            ));
        }
        self.encoder.push(bytes);
        if self.encoder.fault.is_some() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::WriteZero,
                "the binary sink refused the bytes",
            ));
        }
        self.written += bytes.len();
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl<'a> Encoder<'a> {
    fn push(&mut self, bytes: &[u8]) {
        if self.fault.is_some() {
            return;
        }
        if self.cancel.is_some_and(Cancel::cancelled) {
            self.fault = Some(FAULT_CANCELLED.to_string());
            return;
        }
        if let Some(limit) = self.limit
            && self.written.saturating_add(bytes.len()) > limit
        {
            self.limited = true;
            self.fault = Some("the encoded payload exceeds its byte limit".to_string());
            return;
        }
        let written = match &mut self.sink {
            Sink::Blob(buffer) => {
                buffer.extend_from_slice(bytes);
                Ok(())
            }
            Sink::Stream(sink) => sink.write_all(bytes),
        };
        match written {
            Ok(()) => self.written += bytes.len(),
            Err(error) => self.fault = Some(error.to_string()),
        }
    }
}
