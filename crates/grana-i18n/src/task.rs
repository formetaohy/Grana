use std::fmt;

use crate::Language;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Label {
    Saving(String),
    Opening(String),
    Labels,
    Meshes,
    Montage,
    Dataset,
    SpatialData,
    Package,
    Provenance,
    MeasurementPoints(usize),
    Sholl(String),
    DistanceProfile(String),
    MorphProfile(String),
    Colocalization,
    Relations,
    SpatialStatistics,
    Statistics(String),
    Graph(String),
    Localizations,
    SuperResolutionCompose,
    SuperResolutionRender,
    Surfaces,
}

impl Label {
    pub fn text(&self, language: Language) -> String {
        let english = language == Language::English;
        match self {
            Self::Saving(name) => match english {
                true => format!("Saving {name}"),
                false => format!("正在保存 {name}"),
            },
            Self::Opening(name) => match english {
                true => format!("Opening {name}"),
                false => format!("正在打开 {name}"),
            },
            Self::Labels => match english {
                true => "Exporting labels".to_string(),
                false => "正在导出标签".to_string(),
            },
            Self::Meshes => match english {
                true => "Exporting meshes".to_string(),
                false => "正在导出网格".to_string(),
            },
            Self::Montage => match english {
                true => "Plate montage".to_string(),
                false => "孔板拼图".to_string(),
            },
            Self::Dataset => match english {
                true => "Exporting the dataset".to_string(),
                false => "正在导出数据集".to_string(),
            },
            Self::SpatialData => match english {
                true => "Exporting SpatialData".to_string(),
                false => "正在导出 SpatialData".to_string(),
            },
            Self::Package => match english {
                true => "Exporting the share package".to_string(),
                false => "正在导出分享包".to_string(),
            },
            Self::Provenance => match english {
                true => "Exporting the provenance crate".to_string(),
                false => "正在导出溯源包".to_string(),
            },
            Self::MeasurementPoints(count) => match english {
                true => format!("Exporting {count} measurement points"),
                false => format!("正在导出 {count} 个测量点"),
            },
            Self::Sholl(name) => match english {
                true => format!("Exporting the Sholl analysis of {name}"),
                false => format!("正在导出 {name} 的 Sholl 分析"),
            },
            Self::DistanceProfile(name) => match english {
                true => format!("Exporting the distance profile of {name}"),
                false => format!("正在导出 {name} 的距离强度剖面"),
            },
            Self::MorphProfile(name) => match english {
                true => format!("Exporting the morphology profile of {name}"),
                false => format!("正在导出 {name} 的形态剖面"),
            },
            Self::Colocalization => match english {
                true => "Exporting colocalization statistics".to_string(),
                false => "正在导出共定位统计".to_string(),
            },
            Self::Relations => match english {
                true => "Exporting relation pairs".to_string(),
                false => "正在导出关系配对".to_string(),
            },
            Self::SpatialStatistics => match english {
                true => "Exporting spatial statistics".to_string(),
                false => "正在导出空间统计".to_string(),
            },
            Self::Statistics(name) => match english {
                true => format!("Exporting {name} statistics"),
                false => format!("正在导出 {name} 统计"),
            },
            Self::Graph(name) => match english {
                true => format!("Exporting the graph of {name}"),
                false => format!("正在导出 {name} 的图"),
            },
            Self::Localizations => match english {
                true => "Exporting the localizations".to_string(),
                false => "正在导出定位点".to_string(),
            },
            Self::SuperResolutionCompose => match english {
                true => "Composing the super-resolution image".to_string(),
                false => "正在合成超分辨率图像".to_string(),
            },
            Self::SuperResolutionRender => match english {
                true => "Rendering the super-resolution image".to_string(),
                false => "正在渲染超分辨率图像".to_string(),
            },
            Self::Surfaces => match english {
                true => "Tracing surfaces".to_string(),
                false => "正在追踪表面".to_string(),
            },
        }
    }
}

impl fmt::Display for Label {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.text(Language::English))
    }
}
