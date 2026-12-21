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

    pub fn events(&self) -> bool {
        self.events
    }

    pub fn streaming(&self) -> bool {
        self.streaming
    }

    pub fn start(&mut self, subject: impl fmt::Display) {
        self.emit("start", subject);
    }

    pub fn stage(&mut self, stage: Stage) {
        self.emit("step", stage);
    }

    pub fn stage_detail(&mut self, stage: Stage, detail: impl fmt::Display) {
        self.emit("step", format_args!("{stage} {detail}"));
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
        self.emit("progress", format!("{key} {done}/{total}"));
    }

    pub fn metrics(&mut self) {
        let metrics = grana_metric::Metrics::capture();
        self.emit(
            "metrics",
            format!(
                "ms={:.1} mem_peak={} gpu_peak={} cache_hits={} retries={} evict_bytes={}",
                metrics.elapsed_ms(),
                metrics.peak_memory_bytes(),
                metrics.peak_gpu_bytes(),
                metrics.cache_hits(),
                metrics.retries(),
                metrics.evicted_bytes()
            ),
        );
    }

    pub fn done(&mut self, cancelled: bool) {
        self.metrics();
        self.emit("done", format!("cancelled={cancelled}"));
    }

    pub fn failed(&mut self, detail: impl fmt::Display) {
        self.metrics();
        self.emit("failed", detail);
    }

    pub fn emit(&mut self, kind: &str, detail: impl fmt::Display) {
        if self.events {
            let detail = detail.to_string().replace(['\r', '\n'], " ");
            self.line(format!("event {kind} {detail}\n"));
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
