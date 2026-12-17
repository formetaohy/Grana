use crate::labels;
use crate::messages;

labels! {
    title => "Export" / "导出";
    close => "Close export" / "关闭导出";
    view => "View" / "画面";
    objects => "Objects" / "对象";
    tables => "Tables" / "表格";
    project => "Project" / "项目";
    image => "Image" / "图像";
    width => "Width" / "宽度";
    native_screen => "Native screen" / "原生屏幕";
    transparent => "Transparent background" / "透明背景";
    save_image => "Save Image" / "保存图像";
    save_figure => "Save Vector Figure" / "保存矢量图";
    movie => "Movie" / "影片";
    export_movie => "Export Movie (MP4)" / "导出影片 (MP4)";
    export_transparent => "Transparent Movie (MOV)" / "透明影片 (MOV)";
    sequence => "Frame Sequence" / "帧序列";
    export_sequence => "Export Frame Sequence" / "导出帧序列";
    dataset => "Dataset" / "数据集";
    archive => "OME-Zarr / OME-TIFF" / "OME-Zarr / OME-TIFF";
    object_set => "Object Set" / "对象集";
    selected => "This set" / "当前集合";
    no_objects => "No objects to export" / "没有可导出的对象";
    mesh => "Mesh" / "网格";
    labels => "Labels" / "标签";
    label_archive => "Label Archive" / "标签归档";
    all => "All sets" / "全部对象集";
    tracks => "Tracks" / "轨迹";
    localizations => "Localizations" / "定位表";
    layer => "Image" / "图像";
    composite => "Composite" / "合成图";
    measurements => "Measurements" / "测量";
    measurement_points => "Measurement Points" / "测量点";
    chart => "Chart" / "图表";
    coloc => "Colocalization" / "共定位";
    relation => "Relations" / "关系";
    lineage => "Lineage" / "谱系";
    provenance => "Provenance" / "溯源";
    comparison => "Batch Comparison" / "批次比较";
    plate => "Plate Map" / "孔板图";
    share => "Share Package" / "分享包";
    save_project => "Save Project" / "保存项目";
    save_project_as => "Save Project As" / "另存为项目";
    csv => "CSV" / "CSV";
    save_labels => "Save Labels" / "保存标签";
    geff => "GEFF" / "GEFF";
    ctc => "Cell Tracking Challenge" / "Cell Tracking Challenge";
    ro_crate => "RO-Crate" / "RO-Crate";
    png => "PNG" / "PNG";
}

messages! {
    image_width(width: u32) => "{width} px" / "{width} px";
    exporting_frames(frame: u32, total: u32) => "{frame}/{total}" / "{frame}/{total}";
}
