use crate::labels;
use crate::messages;

labels! {
    title => "Export" / "导出";
    close => "Close export" / "关闭导出";
    view => "View" / "画面";
    objects => "Objects" / "对象";
    data => "Data" / "数据";
    project => "Project" / "项目";
    width => "Width" / "宽度";
    native_screen => "Native screen" / "原生屏幕";
    transparent => "Transparent background" / "透明背景";
    save_image => "Save Image" / "保存图像";
    save_figure => "Save Vector Figure" / "保存矢量图";
    movie => "Movie & Frames" / "影片与序列";
    export_movie => "MP4 Movie" / "MP4 影片";
    export_transparent => "Transparent MOV" / "透明 MOV";
    export_sequence => "Frame Sequence" / "帧序列";
    object_set => "Object Set" / "对象集";
    no_objects => "No objects to export" / "没有可导出的对象";
    model => "Model" / "模型";
    selected => "This Set" / "当前集合";
    all_sets => "All Sets" / "全部集合";
    labels => "Labels" / "标签";
    save_labels => "Save Labels" / "保存标签";
    save_all_labels => "Save All" / "全部保存";
    label_archive => "Label Archive" / "标签归档";
    tracks => "Tracks" / "轨迹";
    geff => "GEFF" / "GEFF";
    trackmate => "TrackMate" / "TrackMate";
    ctc => "Cell Tracking Challenge" / "Cell Tracking Challenge";
    localizations => "Localizations" / "定位表";
    hdf5 => "HDF5" / "HDF5";
    layer => "Image" / "图像";
    composite => "Composite" / "合成图";
    measurements => "Measurements" / "测量";
    chart => "Chart" / "图表";
    no_data => "Nothing to export" / "没有可导出的数据";
    measurement_points => "Measurement Points" / "测量点";
    coloc => "Colocalization" / "共定位";
    relation => "Relations" / "关系";
    lineage => "Lineage" / "谱系";
    provenance => "Provenance" / "溯源";
    comparison => "Batch Comparison" / "批次比较";
    plate => "Plate Map" / "孔板图";
    dataset => "Dataset Archive" / "数据集归档";
    export_archive => "Export Archive" / "导出归档";
    spatialdata => "SpatialData" / "SpatialData";
    share => "Share Package" / "分享包";
    export_share => "Export Share Package" / "导出分享包";
    save_project => "Save Project" / "保存项目";
    save_project_as => "Save Project As" / "另存为项目";
    csv => "CSV" / "CSV";
    png => "PNG" / "PNG";
    ro_crate => "RO-Crate" / "RO-Crate";
}

messages! {
    image_width(width: u32) => "{width} px" / "{width} px";
    exporting_frames(frame: u32, total: u32) => "{frame}/{total}" / "{frame}/{total}";
    frame_count(count: u32) => "{count} frames" / "{count} 帧";
    track_count(count: usize) => "{count} tracks" / "{count} 条轨迹";
}
