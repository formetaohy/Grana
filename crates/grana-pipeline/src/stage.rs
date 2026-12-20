use std::fmt;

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
    pub fn text(&self) -> String {
        match self {
            Self::Stitching { tiles, dataset } => format!("Stitching {tiles} tiles of {dataset}"),
            Self::Detecting(name) => format!("Detecting {name}"),
            Self::Importing(name) => format!("Importing {name}"),
            Self::ImportingLocalizations(name) => format!("Importing the localizations of {name}"),
            Self::Clustering(name) => format!("Clustering the localizations of {name}"),
            Self::Filtering(name) => format!("Filtering {name}"),
            Self::Editing(name) => format!("Editing {name}"),
            Self::Tracking(name) => format!("Tracking {name}"),
            Self::Relating { source, target } => format!("Relating {source} to {target}"),
            Self::MeasuringPoints(name) => format!("Measuring the points of {name}"),
            Self::Profiles(name) => format!("Exporting the intensity profiles of {name}"),
            Self::Sholl(name) => format!("Analysing the Sholl shells of {name}"),
            Self::DistanceProfile(name) => format!("Profiling the intensities around {name}"),
            Self::Meshes(name) => format!("Exporting the meshes of {name}"),
            Self::Captures(name) => format!("Rendering the captures of {name}"),
            Self::View { name, dataset } => format!("Rendering the view {name} of {dataset}"),
            Self::Project(name) => format!("Writing the project of {name}"),
            Self::Aligning(name) => format!("Aligning the frames of {name}"),
            Self::Registering(name) => format!("Registering the channels of {name}"),
            Self::Calibrating(name) => format!("Calibrating the point spread function of {name}"),
            Self::Channels(name) => format!("Exporting the derived channels of {name}"),
            Self::SuperResolutionCompose(name) => {
                format!("Composing the super-resolution image of {name}")
            }
            Self::SuperResolutionRender(name) => {
                format!("Rendering the super-resolution image of {name}")
            }
            Self::LabelImage(name) => format!("Writing the label image of {name}"),
            Self::SpatialData(name) => format!("Exporting SpatialData for {name}"),
            Self::Colocalizing { first, second } => format!("Colocalizing {first} with {second}"),
            Self::ColocalizingObjects(name) => format!("Colocalizing the objects of {name}"),
        }
    }
}

impl fmt::Display for Stage {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.text())
    }
}
