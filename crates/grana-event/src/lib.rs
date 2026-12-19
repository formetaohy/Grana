use std::io::{BufRead, Write};
use std::sync::mpsc::{Receiver, channel};

use grana_sync::Cancel;

pub struct Stream {
    events: bool,
    streaming: bool,
    output: String,
}

impl Stream {
    pub fn new(events: bool, control: bool) -> Self {
        Self {
            events,
            streaming: events || control,
            output: String::new(),
        }
    }

    pub fn events(&self) -> bool {
        self.events
    }

    pub fn streaming(&self) -> bool {
        self.streaming
    }

    pub fn emit(&mut self, kind: &str, detail: impl std::fmt::Display) {
        if self.events {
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
