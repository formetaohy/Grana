use std::io::IsTerminal;
use std::time::{Duration, Instant};

const INTERVAL: Duration = Duration::from_millis(120);

pub(crate) struct Progress {
    terminal: bool,
    label: String,
    width: usize,
    milestone: u64,
    last: Instant,
    line: bool,
}

impl Progress {
    pub(crate) fn new() -> Self {
        Self {
            terminal: std::io::stderr().is_terminal(),
            label: String::new(),
            width: 0,
            milestone: 0,
            last: Instant::now() - INTERVAL,
            line: false,
        }
    }

    pub(crate) fn stage(&mut self, text: impl AsRef<str>) {
        self.end();
        grana_base::alert!("{}", text.as_ref());
    }

    pub(crate) fn update(&mut self, label: &str, done: usize, total: usize) {
        if total == 0 {
            return;
        }
        let done = done.min(total);
        let percent = (done as u64 * 100) / total as u64;
        if self.label != label {
            self.end();
            self.label.push_str(label);
            self.milestone = u64::MAX;
        }
        if self.terminal {
            if done < total && self.last.elapsed() < INTERVAL {
                return;
            }
            self.last = Instant::now();
            let line = format!("{label} {percent:>3}% ({done}/{total})");
            let padded = self.width.saturating_sub(line.len());
            self.width = line.len().max(self.width);
            self.line = true;
            grana_base::progress!("\r{line}{}", " ".repeat(padded));
            return;
        }
        let milestone = percent / 10;
        if self.milestone == u64::MAX
            || milestone != self.milestone
            || done == total && self.milestone < 10
        {
            self.milestone = milestone;
            grana_base::alert!("{label} {percent:>3}% ({done}/{total})");
        }
    }

    pub(crate) fn finish(&mut self) {
        self.end();
    }

    fn end(&mut self) {
        if self.line {
            grana_base::alert!("");
            self.line = false;
            self.width = 0;
        }
        self.label.clear();
    }
}

impl Drop for Progress {
    fn drop(&mut self) {
        self.end();
    }
}
