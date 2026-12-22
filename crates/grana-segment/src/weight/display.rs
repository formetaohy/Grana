use std::io::IsTerminal;
use std::path::Path;
use std::time::{Duration, Instant};

const MIB: f64 = (1024 * 1024) as f64;
const INTERVAL: Duration = Duration::from_millis(120);

pub(crate) struct Download {
    terminal: bool,
    line: bool,
    last: Instant,
    shown: Option<u64>,
}

impl Download {
    pub(crate) fn new(total: u64) -> Self {
        grana_base::alert!(
            "warn downloading Cellpose-SAM weights (cpsam_v2, {:.1} MiB): BSD-3-Clause weights trained on CC-BY-NC data, non-commercial use only",
            mib(total)
        );
        Self {
            terminal: std::io::stderr().is_terminal(),
            line: false,
            last: Instant::now() - INTERVAL,
            shown: None,
        }
    }

    pub(crate) fn update(&mut self, done: u64, total: u64) {
        if total == 0 {
            return;
        }
        let percent = done.saturating_mul(100) / total;
        if self.terminal {
            if done < total && self.last.elapsed() < INTERVAL {
                return;
            }
            self.last = Instant::now();
            self.line = true;
            self.shown = Some(percent);
            grana_base::progress!(
                "\rdownloading Cellpose-SAM weights {percent:>3}% ({:.1}/{:.1} MiB)",
                mib(done),
                mib(total)
            );
            return;
        }
        if self.shown == Some(percent) {
            return;
        }
        let milestone = percent / 10;
        if self.shown.is_some_and(|shown| shown / 10 == milestone) && done < total {
            return;
        }
        self.shown = Some(percent);
        grana_base::alert!(
            "downloading Cellpose-SAM weights {percent:>3}% ({:.1}/{:.1} MiB)",
            mib(done),
            mib(total)
        );
    }

    pub(crate) fn finish(mut self, path: &Path) {
        if self.line {
            grana_base::alert!("");
            self.line = false;
        }
        grana_base::alert!("downloaded Cellpose-SAM weights to {}", path.display());
    }
}

impl Drop for Download {
    fn drop(&mut self) {
        if self.line {
            grana_base::alert!("");
        }
    }
}

fn mib(bytes: u64) -> f64 {
    bytes as f64 / MIB
}
