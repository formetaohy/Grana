pub(crate) fn frame_of(time: u32, frames: u32, seconds: f32) -> String {
    format!("frame {time} of {frames} · {seconds:.2} s")
}

pub(crate) fn single_frame() -> &'static str {
    "single frame"
}

pub(crate) fn count(name: &str, count: usize, noun: &str) -> String {
    format!("{name} · {count} {noun}")
}

pub(crate) fn title(name: &str, metric: &str) -> String {
    format!("{name} · {metric}")
}

pub(crate) fn track_title(name: &str, metric: &str) -> String {
    format!("{name} tracks · {metric}")
}

pub(crate) fn spots_noun() -> &'static str {
    "spots"
}

pub(crate) fn objects_noun() -> &'static str {
    "objects"
}

pub(crate) fn filaments_noun() -> &'static str {
    "filaments"
}

pub(crate) fn cells_noun() -> &'static str {
    "cells"
}

pub(crate) fn spines_noun() -> &'static str {
    "spines"
}
