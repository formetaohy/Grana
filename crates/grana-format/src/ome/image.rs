#[derive(Default)]
pub struct Image {
    pub name: Option<String>,
    pub binary_only: bool,
    pub dimension_order: Option<String>,
    pub size_x: Option<u32>,
    pub size_y: Option<u32>,
    pub size_z: Option<u32>,
    pub size_c: Option<u32>,
    pub size_t: Option<u32>,
    pub physical: [Option<f32>; 3],
    pub interval: Option<f32>,
    pub channels: Vec<Channel>,
    pub tiff_data: Vec<TiffData>,
    pub planes: Vec<Plane>,
    pub annotations: Vec<(String, String)>,
}

impl Image {
    pub fn annotation(&self, key: &str) -> Option<&str> {
        self.annotations
            .iter()
            .find(|(held, _)| held == key)
            .map(|(_, value)| value.as_str())
    }
}

pub struct Channel {
    pub illumination_type: Option<String>,
    pub contrast_method: Option<String>,
    pub acquisition_mode: Option<String>,
    pub name: Option<String>,
    pub tint: Option<[f32; 3]>,
}

#[derive(Default, Clone)]
pub struct TiffData {
    pub ifd: u32,
    pub z: u32,
    pub c: u32,
    pub t: u32,
    pub planes: u32,
    pub file: Option<String>,
    pub uuid: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum StagePosition {
    Micrometres(f32),
    ReferenceFrame(f32),
}

#[derive(Default, Clone)]
pub struct Plane {
    pub z: u32,
    pub c: u32,
    pub t: u32,
    pub position: [Option<StagePosition>; 3],
}
