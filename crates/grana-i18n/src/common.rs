use crate::labels;

labels! {
    cancel => "Cancel" / "取消";
    close => "Close" / "关闭";
    done => "Done" / "完成";
    clear => "Clear" / "清除";
    discard => "Discard" / "放弃";
    ok => "OK" / "确定";
    remove => "Remove" / "移除";
    save => "Save" / "保存";
    open => "Open" / "打开";
    apply => "Apply" / "应用";
    reset => "Reset" / "重置";
    none => "None" / "无";
    all => "All" / "全部";
    current => "Current" / "当前";
    minimum => "Minimum" / "最小值";
    maximum => "Maximum" / "最大值";
    frame => "Frame" / "帧";
    frames => "Frames" / "帧";
    time => "Time" / "时间";
    track => "Track" / "轨迹";
    tracks => "Tracks" / "轨迹";
    molecules => "Molecules" / "分子";
    object => "Object" / "对象";
    objects => "Objects" / "对象";
    every_frame => "Every frame" / "每一帧";
    single_frame => "Single frame" / "单帧";
    whole_volume => "Whole volume" / "整个体数据";
    whole_volume_title => "Whole Volume" / "整个体数据";
    untitled => "Untitled" / "未命名";
    blocks => "blocks" / "块";
    tiles => "tiles" / "瓦片";
    beads => "beads" / "微球";
    steps => "steps" / "步";
    preparing => "Preparing" / "准备中";
}

use crate::messages;

messages! {
    frame_prefix(time: u32) => "Frame {time} · " / "第 {time} 帧 · ";
    progress(done: usize, total: usize, unit: &str) => "{done}/{total} {unit}" / "{done}/{total} {unit}";
}
