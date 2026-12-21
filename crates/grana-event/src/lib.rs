use std::collections::HashMap;
use std::fmt;
use std::io::{BufRead, Write};
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

use grana_sync::Cancel;

const PROGRESS_INTERVAL: Duration = Duration::from_millis(100);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stage {
    Open,
    Prepare,
    Recipe,
    Render,
    Analyze,
    Register,
    Restore,
    Write,
    Save,
    Encode,
    Compare,
}

impl Stage {
    pub fn name(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::Prepare => "prepare",
            Self::Recipe => "recipe",
            Self::Render => "render",
            Self::Analyze => "analyze",
            Self::Register => "register",
            Self::Restore => "restore",
            Self::Write => "write",
            Self::Save => "save",
            Self::Encode => "encode",
            Self::Compare => "compare",
        }
    }
}

impl fmt::Display for Stage {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.name())
    }
}

pub struct Event {
    kind: &'static str,
    fields: Vec<(&'static str, String)>,
}

impl Event {
    pub fn new(kind: &'static str) -> Self {
        Self {
            kind,
            fields: Vec::new(),
        }
    }

    pub fn field(mut self, key: &'static str, value: impl fmt::Display) -> Self {
        self.fields.push((key, value.to_string()));
        self
    }

    fn render(&self) -> String {
        let mut line = format!("event {}", self.kind);
        for (key, value) in &self.fields {
            line.push(' ');
            line.push_str(key);
            line.push('=');
            line.push_str(&encode(value));
        }
        line
    }
}

fn encode(value: &str) -> String {
    let plain = !value.is_empty()
        && value
            .chars()
            .all(|character| !character.is_whitespace() && !matches!(character, '=' | '"' | '\\'));
    if plain {
        return value.to_string();
    }
    let mut quoted = String::with_capacity(value.len() + 2);
    quoted.push('"');
    for character in value.chars() {
        match character {
            '"' => quoted.push_str("\\\""),
            '\\' => quoted.push_str("\\\\"),
            '\n' => quoted.push_str("\\n"),
            '\r' => quoted.push_str("\\r"),
            '\t' => quoted.push_str("\\t"),
            other if other.is_control() => {
                use std::fmt::Write as _;
                let _ = write!(quoted, "\\u{:04x}", other as u32);
            }
            other => quoted.push(other),
        }
    }
    quoted.push('"');
    quoted
}

struct Progress {
    last: Instant,
    done: usize,
    total: usize,
}

pub struct Stream {
    events: bool,
    streaming: bool,
    output: String,
    progress: HashMap<String, Progress>,
}

impl Stream {
    pub fn new(events: bool, control: bool) -> Self {
        grana_metric::start();
        Self {
            events,
            streaming: events || control,
            output: String::new(),
            progress: HashMap::new(),
        }
    }

    pub fn streaming(&self) -> bool {
        self.streaming
    }

    pub fn start(&mut self, operation: &str, target: impl fmt::Display) {
        self.emit(
            Event::new("start")
                .field("op", operation)
                .field("target", target),
        );
    }

    pub fn stage(&mut self, stage: Stage) {
        self.emit(Event::new("step").field("stage", stage));
    }

    pub fn stage_detail(&mut self, stage: Stage, detail: impl fmt::Display) {
        self.emit(
            Event::new("step")
                .field("stage", stage)
                .field("detail", detail),
        );
    }

    pub fn progress(&mut self, key: &str, done: usize, total: usize) {
        if !self.events {
            return;
        }
        let now = Instant::now();
        let emit = match self.progress.get(key) {
            None => true,
            Some(held) => {
                (held.done != done || held.total != total)
                    && (done >= total || now.duration_since(held.last) >= PROGRESS_INTERVAL)
            }
        };
        if !emit {
            return;
        }
        self.progress.insert(
            key.to_string(),
            Progress {
                last: now,
                done,
                total,
            },
        );
        self.emit(
            Event::new("progress")
                .field("key", key)
                .field("done", done)
                .field("total", total),
        );
    }

    pub fn metrics(&mut self) {
        let metrics = grana_metric::Metrics::capture();
        self.emit(
            Event::new("metrics")
                .field("ms", format!("{:.1}", metrics.elapsed_ms()))
                .field("mem_peak", metrics.peak_memory_bytes())
                .field("gpu_peak", metrics.peak_gpu_bytes())
                .field("cache_hits", metrics.cache_hits())
                .field("retries", metrics.retries())
                .field("evict_bytes", metrics.evicted_bytes()),
        );
    }

    pub fn done(&mut self, cancelled: bool) {
        self.metrics();
        self.emit(Event::new("done").field("cancelled", cancelled));
    }

    pub fn failed(&mut self, detail: impl fmt::Display) {
        self.metrics();
        self.emit(Event::new("failed").field("detail", detail));
    }

    pub fn emit(&mut self, event: Event) {
        if self.events {
            let line = event.render().replace(['\r', '\n'], " ");
            self.line(format!("{line}\n"));
        }
    }

    pub fn control(&mut self, response: &str) {
        if !response.is_empty() {
            self.line(format!("control {response}\n"));
        }
    }

    pub fn line(&mut self, line: String) {
        if self.streaming {
            print!("{line}");
            let _ = std::io::stdout().flush();
        } else {
            self.output.push_str(&line);
        }
    }

    pub fn finish(self) -> String {
        self.output
    }
}

pub struct Control {
    cancel: Cancel,
    lines: Option<Receiver<String>>,
}

impl Control {
    pub fn new(enabled: bool, cancel: Cancel) -> Self {
        if !enabled {
            return Self {
                cancel,
                lines: None,
            };
        }
        let (sender, receiver) = channel();
        let trigger = cancel.clone();
        std::thread::Builder::new()
            .name("grana-control".to_string())
            .spawn(move || {
                let stdin = std::io::stdin();
                for line in stdin.lock().lines() {
                    let Ok(line) = line else {
                        break;
                    };
                    if line.trim() == "cancel" {
                        trigger.trigger();
                    }
                    if sender.send(line).is_err() {
                        break;
                    }
                }
            })
            .expect("the control reader starts");
        Self {
            cancel,
            lines: Some(receiver),
        }
    }

    pub fn silent() -> Self {
        Self {
            cancel: Cancel::new(),
            lines: None,
        }
    }

    pub fn cancel(&self) -> &Cancel {
        &self.cancel
    }

    pub fn cancelled(&self) -> bool {
        self.cancel.cancelled()
    }

    pub fn poll(&mut self, stream: &mut Stream, respond: &mut dyn FnMut(&str) -> String) {
        let Some(lines) = &self.lines else {
            return;
        };
        while let Ok(line) = lines.try_recv() {
            stream.control(&respond(&line));
        }
    }

    pub fn poll_cancel(&mut self, stream: &mut Stream) {
        let mut respond = cancel_only;
        self.poll(stream, &mut respond);
    }
}

pub fn cancel_only(line: &str) -> String {
    let line = line.trim();
    if line.is_empty() {
        return String::new();
    }
    match line {
        "cancel" => "ok cancel".to_string(),
        other => format!("error unknown command {other}; use cancel"),
    }
}
