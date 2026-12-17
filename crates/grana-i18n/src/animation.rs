use crate::Language;
use crate::labels;
use crate::messages;

labels! {
    timeline => "Timeline" / "时间轴";
    animations => "Animations" / "动画";
    save_animation => "Save animation" / "保存动画";
    delete_animation => "Delete animation" / "删除动画";
    preview => "Preview" / "预览";
    pause => "Pause" / "暂停";
    keyframe => "Keyframe" / "关键帧";
    delete_keyframe => "Delete keyframe" / "删除关键帧";
    add_keyframe => "No keyframes" / "暂无关键帧";
    frame_rate => "Frame rate" / "帧率";
    duration => "Duration" / "时长";
}

messages! {
    fps_frames(frames: u32) => "fps · {frames}f" / "fps · {frames} 帧";
    duration_data(seconds: f32) => "s ({seconds:.1}s)" / "s ({seconds:.1}s)";
}

pub fn keyframe_count(language: Language, count: usize) -> String {
    let _ = language;
    format!("{count}")
}
