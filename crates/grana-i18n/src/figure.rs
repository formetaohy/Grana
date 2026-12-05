use crate::labels;
use crate::messages;

labels! {
    single_frame => "single frame" / "单帧";
    object => "Object" / "对象";
    tracks => "tracks" / "轨迹";
    target => "target" / "目标";
    children => "children" / "子对象";
}

messages! {
    frame_of(time: u32, frames: u32, seconds: f32) => "frame {time} of {frames} · {seconds:.2} s" / "第 {time} 帧/共 {frames} 帧 · {seconds:.2} s";
    count(name: &str, count: usize, noun: &str) => "{name} · {count} {noun}" / "{name} · {count} {noun}";
    title(name: &str, metric: &str) => "{name} · {metric}" / "{name} · {metric}";
    track_title(name: &str, metric: &str) => "{name} tracks · {metric}" / "{name} 轨迹 · {metric}";
}
