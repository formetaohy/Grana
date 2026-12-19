use std::fmt;

use crate::Language;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Stage {
    Stitching { tiles: usize, dataset: String },
    Detecting(String),
    Importing(String),
    ImportingLocalizations(String),
    Clustering(String),
    Filtering(String),
    Editing(String),
    Tracking(String),
    Relating { source: String, target: String },
    MeasuringPoints(String),
    Profiles(String),
    Sholl(String),
    DistanceProfile(String),
    Meshes(String),
    Captures(String),
    View { name: String, dataset: String },
    Project(String),
    Aligning(String),
    Registering(String),
    Calibrating(String),
    Channels(String),
    SuperResolutionCompose(String),
    SuperResolutionRender(String),
    LabelImage(String),
    SpatialData(String),
    Colocalizing { first: String, second: String },
    ColocalizingObjects(String),
}

impl Stage {
    pub fn text(&self, language: Language) -> String {
        let english = language == Language::English;
        match self {
            Self::Stitching { tiles, dataset } => match english {
                true => format!("Stitching {tiles} tiles of {dataset}"),
                false => format!("正在拼接 {dataset} 的 {tiles} 块瓦片"),
            },
            Self::Detecting(name) => match english {
                true => format!("Detecting {name}"),
                false => format!("正在检测 {name}"),
            },
            Self::Importing(name) => match english {
                true => format!("Importing {name}"),
                false => format!("正在导入 {name}"),
            },
            Self::ImportingLocalizations(name) => match english {
                true => format!("Importing the localizations of {name}"),
                false => format!("正在导入 {name} 的定位点"),
            },
            Self::Clustering(name) => match english {
                true => format!("Clustering the localizations of {name}"),
                false => format!("正在对 {name} 的定位点聚类"),
            },
            Self::Filtering(name) => match english {
                true => format!("Filtering {name}"),
                false => format!("正在过滤 {name}"),
            },
            Self::Editing(name) => match english {
                true => format!("Editing {name}"),
                false => format!("正在编辑 {name}"),
            },
            Self::Tracking(name) => match english {
                true => format!("Tracking {name}"),
                false => format!("正在追踪 {name}"),
            },
            Self::Relating { source, target } => match english {
                true => format!("Relating {source} to {target}"),
                false => format!("正在关联 {source} 与 {target}"),
            },
            Self::MeasuringPoints(name) => match english {
                true => format!("Measuring the points of {name}"),
                false => format!("正在测量 {name} 的点"),
            },
            Self::Profiles(name) => match english {
                true => format!("Exporting the intensity profiles of {name}"),
                false => format!("正在导出 {name} 的强度剖面"),
            },
            Self::Sholl(name) => match english {
                true => format!("Analysing the Sholl shells of {name}"),
                false => format!("正在分析 {name} 的 Sholl 壳层"),
            },
            Self::DistanceProfile(name) => match english {
                true => format!("Profiling the intensities around {name}"),
                false => format!("正在计算 {name} 的距离强度剖面"),
            },
            Self::Meshes(name) => match english {
                true => format!("Exporting the meshes of {name}"),
                false => format!("正在导出 {name} 的网格"),
            },
            Self::Captures(name) => match english {
                true => format!("Rendering the captures of {name}"),
                false => format!("正在渲染 {name} 的抓图"),
            },
            Self::View { name, dataset } => match english {
                true => format!("Rendering the view {name} of {dataset}"),
                false => format!("正在渲染 {dataset} 的视图 {name}"),
            },
            Self::Project(name) => match english {
                true => format!("Writing the project of {name}"),
                false => format!("正在写出 {name} 的工程"),
            },
            Self::Aligning(name) => match english {
                true => format!("Aligning the frames of {name}"),
                false => format!("正在对齐 {name} 的帧"),
            },
            Self::Registering(name) => match english {
                true => format!("Registering the channels of {name}"),
                false => format!("正在配准 {name} 的通道"),
            },
            Self::Calibrating(name) => match english {
                true => format!("Calibrating the point spread function of {name}"),
                false => format!("正在标定 {name} 的点扩散函数"),
            },
            Self::Channels(name) => match english {
                true => format!("Exporting the derived channels of {name}"),
                false => format!("正在导出 {name} 的派生通道"),
            },
            Self::SuperResolutionCompose(name) => match english {
                true => format!("Composing the super-resolution image of {name}"),
                false => format!("正在合成 {name} 的超分辨率图像"),
            },
            Self::SuperResolutionRender(name) => match english {
                true => format!("Rendering the super-resolution image of {name}"),
                false => format!("正在渲染 {name} 的超分辨率图像"),
            },
            Self::LabelImage(name) => match english {
                true => format!("Writing the label image of {name}"),
                false => format!("正在写出 {name} 的标签图像"),
            },
            Self::SpatialData(name) => match english {
                true => format!("Exporting SpatialData for {name}"),
                false => format!("正在导出 {name} 的 SpatialData"),
            },
            Self::Colocalizing { first, second } => match english {
                true => format!("Colocalizing {first} with {second}"),
                false => format!("正在共定位 {first} 与 {second}"),
            },
            Self::ColocalizingObjects(name) => match english {
                true => format!("Colocalizing the objects of {name}"),
                false => format!("正在共定位 {name} 的对象"),
            },
        }
    }
}

impl fmt::Display for Stage {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.text(Language::English))
    }
}
