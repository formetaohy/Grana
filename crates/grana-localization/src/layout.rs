use grana_object::{LocalizationSpec, SpotWeight};

use super::{
    FLOOR, LocalizationDepth, LocalizationGeometry, LocalizationSource, LocalizationSurvey,
    rasterize,
};

pub struct LocalizationLayout {
    survey: LocalizationSurvey,
    low: [f32; 2],
    span: [f32; 2],
    blur: f32,
    geometry: LocalizationGeometry,
    depth: LocalizationDepth,
}

impl LocalizationLayout {
    pub fn new(
        source: &dyn LocalizationSource,
        spec: LocalizationSpec,
        camera_pixel: f32,
        progress: &dyn Fn(usize, usize) -> bool,
    ) -> Result<Option<Self>, String> {
        assert!(
            camera_pixel.is_finite() && camera_pixel > 0.0,
            "a localization layout knows its camera pixel"
        );
        if source.is_empty() {
            return Ok(None);
        }
        let Some(survey) = LocalizationSurvey::scan(source, spec.filter(), progress) else {
            return Ok(None);
        };
        if survey.localizations() == 0 {
            return Ok(None);
        }
        let (low, high) = survey
            .bounds()
            .ok_or_else(|| "the localizations lie at an infinite position".to_string())?;
        let span = [0, 1].map(|axis| (high[axis] - low[axis]).max(FLOOR));
        let blur = spec.blur() * 0.001;
        let pixel = spec.pixel() * 0.001;
        let geometry = rasterize(&spec, low, span, pixel, blur)?;
        let depth = survey.depth(spec.depth() * 0.001)?;
        Ok(Some(Self {
            survey,
            low,
            span,
            blur,
            geometry,
            depth,
        }))
    }

    pub fn geometry(&self) -> LocalizationGeometry {
        self.geometry
    }

    pub fn depth(&self) -> LocalizationDepth {
        self.depth
    }

    pub fn groups(&self) -> &super::Groups {
        self.survey.groups()
    }

    pub fn weight(&self) -> SpotWeight {
        self.survey.weight()
    }

    pub fn localizations(&self) -> u64 {
        self.survey.localizations()
    }

    pub(super) fn survey(&self) -> &LocalizationSurvey {
        &self.survey
    }

    pub(super) fn low(&self) -> [f32; 2] {
        self.low
    }

    pub(super) fn span(&self) -> [f32; 2] {
        self.span
    }

    pub(super) fn blur(&self) -> f32 {
        self.blur
    }
}
