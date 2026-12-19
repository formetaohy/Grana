use crate::labels;
use crate::messages;

labels! {
    choose_datasets => "Choose a folder of datasets" / "选择数据集文件夹";
    batch_output => "Choose a folder for the batch statistics" / "选择批次统计文件夹";
    open_batch_run => "Open a batch run" / "打开批次运行";
    export_provenance => "Export the provenance crate into a folder" / "将溯源包导出到文件夹";
    export_coloc => "Export colocalization statistics" / "导出共定位统计";
    export_points => "Export measurement points" / "导出测量点";
    export_sholl => "Export the Sholl analysis" / "导出 Sholl 分析";
    export_distance_profile_csv => "Export the distance profile table" / "导出距离剖面表";
    export_distance_profile_svg => "Export the distance profile chart" / "导出距离剖面图";
    export_morph_profile_csv => "Export the morphology profile table" / "导出形态剖面表";
    export_morph_profile_svg => "Export the morphology profile chart" / "导出形态剖面图";
    export_spatial => "Export the spatial statistics" / "导出空间统计";
    open_geff => "Open a GEFF tracking graph" / "打开 GEFF 追踪图";
    open_trackmate => "Open a TrackMate tracking file" / "打开 TrackMate 追踪文件";
    open_localizations => "Open a localization table" / "打开定位表";
    export_geff => "Export a GEFF tracking graph" / "导出 GEFF 追踪图";
    export_trackmate => "Export a TrackMate tracking file" / "导出 TrackMate 追踪文件";
    export_ctc => "Export a Cell Tracking Challenge lineage" / "导出 Cell Tracking Challenge 谱系";
    export_picasso => "Export a Picasso localization table" / "导出 Picasso 定位表";
    export_composed_superres => "Export the composed super-resolution image" / "导出合成超分辨率图像";
    export_package => "Export the share package into a folder" / "将分享包导出到文件夹";
    export_plate => "Export the plate montage" / "导出孔板拼图";
    open_protocol => "Open an analysis protocol" / "打开分析协议";
    save_protocol => "Save the analysis protocol" / "保存分析协议";
    open_pixel_preset => "Open a pixel classifier preset" / "打开像素分类器预设";
    open_classifier_preset => "Open an object classifier preset" / "打开对象分类器预设";
    install_plugin => "Choose a plugin folder" / "选择插件文件夹";
    open_table => "Open a measurement table" / "打开测量表格";
    save_pixel_preset => "Save the pixel classifier preset" / "保存像素分类器预设";
    save_classifier_preset => "Save the object classifier preset" / "保存对象分类器预设";
    open_psf => "Open a point spread function" / "打开点扩散函数";
    save_psf => "Save the point spread function" / "保存点扩散函数";
    export_dataset => "Export the dataset as an OME-Zarr or OME-TIFF archive" / "将数据集导出为 OME-Zarr 或 OME-TIFF 归档";
    export_spatialdata => "Export the dataset as a SpatialData store" / "将数据集导出为 SpatialData 存储";
    export_every_mesh => "Export every object mesh" / "导出全部对象网格";
    export_every_mesh_folders => "Export every object mesh into folders" / "将全部对象网格导出到多个文件夹";
    export_every_mesh_folder => "Export every object mesh into a folder" / "将全部对象网格导出到文件夹";
    filter_csv => "CSV" / "CSV";
    filter_png => "PNG" / "PNG";
    filter_ome_tiff => "OME-TIFF" / "OME-TIFF";
    filter_ome_zarr => "OME-Zarr" / "OME-Zarr";
    filter_spatialdata => "SpatialData" / "SpatialData";
    filter_ome_tiff_pyramid => "OME-TIFF pyramid" / "OME-TIFF 金字塔";
    filter_label_archive => "Grana label archive" / "Grana 标签归档";
    filter_protocol => "grana protocol" / "Grana 协议";
    filter_pixel_preset => "Pixel classifier preset" / "像素分类器预设";
    filter_classifier_preset => "Object classifier preset" / "对象分类器预设";
    filter_psf => "Point spread function" / "点扩散函数";
    filter_localizations => "Localization table" / "定位表";
    filter_trackmate => "TrackMate XML" / "TrackMate XML";
    filter_picasso => "Picasso HDF5" / "Picasso HDF5";
    filter_table => "Measurement table" / "测量表格";
}

messages! {
    export_label_archive(name: &str) => "Export the {name} labels as an archive" / "将 {name} 标签导出为标签归档";
    export_measure(name: &str) => "Export {name} statistics" / "导出 {name} 统计";
    export_relation(name: &str) => "Export {name} pairs" / "导出 {name} 配对";
    export_mesh(name: &str) => "Export {name} mesh" / "导出 {name} 网格";
    export_mesh_folders(name: &str) => "Export {name} mesh into folders" / "将 {name} 网格导出到多个文件夹";
    export_mesh_folder(name: &str) => "Export {name} mesh into a folder" / "将 {name} 网格导出到文件夹";
    export_superres(name: &str) => "Export the {name} super-resolution image" / "导出 {name} 超分辨率图像";
}
