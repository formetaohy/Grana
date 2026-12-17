use crate::{labels, messages};

labels! {
    share_tag => "share report" / "分享报告";
    reproduce_title => "How the analysis reproduces" / "分析如何复现";
    reproduce_note => "protocol.toml replays these steps over the dataset in this package." / "protocol.toml 在本包的数据集上重放这些步骤。";
    holds_title => "What this package holds" / "本包包含的内容";
    recorded_view_alt => "the recorded view" / "记录的视图";
    no_view => "no recorded view" / "无记录视图";
    measurement => "measurement" / "测量项";
    unit => "unit" / "单位";
    support_label => "n" / "n";
    object_one => "object" / "对象";
    object_many => "objects" / "对象";
    track_one => "track" / "轨迹";
    track_many => "tracks" / "轨迹";
    dimensions => "dimensions" / "尺寸";
    voxel_size => "voxel size" / "体素大小";
    field_of_view => "field of view" / "视野";
    time => "time" / "时间";
    channels => "channels" / "通道";
    object_sets_label => "object sets" / "对象集";
    stored_levels => "stored levels" / "存储层级";
    series => "series" / "序列";
    calibration => "calibration" / "校准";
    calibration_project => "the project overrides the voxel size the file records" / "项目覆盖了文件记录的体素大小";
    calibration_inferred => "inferred from the plane positions" / "根据平面位置推断";
    calibration_assumed => "assumed to equal the lateral spacing" / "假定与横向间距相同";
    calibration_declared => "declared for uncalibrated data" / "未校准数据的声明值";
    calibration_uncalibrated => "not recorded; measurements stay in voxel units" / "未记录，测量保持体素单位";
    source_fingerprint => "source fingerprint" / "源指纹";
}

messages! {
    footer(version: &str, created: &str) => "Grana {version} wrote this report on {created}. The recorded analysis opens in Grana from analysis.grana; every table is a plain CSV file beside it." / "Grana {version} 于 {created} 写出此报告。记录的可在 Grana 中通过 analysis.grana 打开，每个表格都是旁边的普通 CSV 文件。";
    every_object(file: &str) => "every object, frame by frame: {file}" / "逐帧记录每个对象：{file}";
    statistics_of(name: &str) => "Statistics of {name}" / "{name} 的统计";
    statistics_note(name: &str) => "statistics over every frame of {name}" / "{name} 所有帧的统计";
    support(present: usize, rows: usize) => "{present} of {rows}" / "{present} / {rows}";
    dimensions_value(x: &str, y: &str, z: &str) => "{x} × {y} × {z} voxels" / "{x} × {y} × {z} 体素";
    spacing_value(x: &str, y: &str, z: &str, unit: &str) => "{x} × {y} × {z} {unit}" / "{x} × {y} × {z} {unit}";
    frames_value(frames: u32, interval: &str) => "{frames} frames · {interval} s apart" / "{frames} 帧 · 间隔 {interval} s";
    one_frame() => "one frame" / "单帧";
    object_sets_value(sets: usize, objects: &str) => "{sets} · {objects} objects" / "{sets} · {objects} 个对象";
    ratio_value(part: usize, whole: usize) => "{part} of {whole}" / "{part} / {whole}";
    file_dataset(data: &str) => "{data} — the dataset this analysis reads" / "{data} — 本分析读取的数据集";
    file_imports(file: &str) => "{file} — the external files this analysis reads" / "{file} — 本分析读取的外部文件";
    file_project(file: &str) => "{file} — the recorded analysis, opens in Grana" / "{file} — 记录的分析，可在 Grana 中打开";
    file_report(file: &str) => "{file} — this report" / "{file} — 本报告";
    file_manifest(file: &str) => "{file} — the manifest of this package" / "{file} — 本包的清单";
    file_thumbnail(file: &str) => "{file} — the recorded view of this report" / "{file} — 本报告记录的视图";
    file_protocol(file: &str) => "{file} — the steps that reproduce the analysis" / "{file} — 复现分析的步骤";
    file_objects(file: &str, label: &str) => "{file} — every object of {label} at every frame" / "{file} — {label} 每一帧的全部对象";
    crate_description() => "A share package that records an analysis" / "记录了一次分析的分享包";
    crate_project() => "the recorded analysis" / "记录的分析";
    crate_protocol() => "the protocol that reproduces the analysis" / "复现分析的协议";
    crate_dataset() => "the dataset this analysis reads" / "本分析读取的数据集";
    crate_imports() => "the external files this analysis reads" / "本分析读取的外部文件";
    crate_objects(label: &str) => "the objects of {label} at every frame" / "{label} 每一帧的全部对象";
    crate_action(name: &str, label: &str) => "{name} of {label}" / "{label} 的 {name}";
    crate_action_description(name: &str, version: u32, objects: usize) => "{name} v{version} over {objects} objects" / "{name} v{version}，共 {objects} 个对象";
    crate_report() => "a self contained report that reads in a browser" / "可在浏览器中阅读的独立报告";
    crate_thumbnail() => "the recorded view of this report" / "本报告记录的视图";
}
