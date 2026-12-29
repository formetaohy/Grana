use grana_core::{Clip, Fingerprint, Intensity, Region, Stop, TransferFunction};
use grana_display::{CameraState, Palette, Shading};
use grana_geometry::Bounds;
use grana_measure::{ChildField, ChildMetric, ClassifierState, Grouping, Measurement, Unit};
use grana_measure::{
    ColocCell, ColocCost, ColocFrame, ColocJoint, ColocMoments, ColocPair, ColocSeries,
    ColocSeriesInfo, ColocSettings, ColocSignificance, ColocThresholds, ObjectColoc,
    ObjectColocValue,
};
use grana_object::{
    CellSet, FilamentSet, FilamentStatistics, FilamentTopology, IntensityTable, Link,
    LinkConfidence, MorphAxis, ObjectIds, RelationFrame, SampleStatistics, Skeleton, SpineEditKind,
    SpineSet, SpineStatistics, SpotEditKind, SurfaceSet, SurfaceStatistics, Track, TrackIds,
    TrackLink, TrackNode, TrackSet,
};
use grana_scene::animation::{Animations, Keyframe, Look, Timeline};
use grana_scene::{
    Alignment, Annotation, AnnotationKind, AnnotationState, ChannelState, ColocResult, ColocState,
    ColorState, ColumnKey, Criteria, Curation, DerivedSpec, DistanceProfileEntry, Drift, Drifts,
    ExternalColumn, FilterRange, LabelExport, LassoPath, LocalizationSource, MeasureState,
    MorphProfile, ObjectFrame, ObjectParams, Presentation, Provenance, Recipe, Registration,
    RelationState, SceneState, Seeds, SetState, TrackAnchor, TrackEdit, TrackStyle, Visibility,
};
use grana_warp::Warp;

use grana_base::codec::Encoder;
use grana_store::Payload;

use crate::codec::Encode;
use crate::project::{Export, NamedView, Pane, Project, Shape, Source, ViewState};

pub(crate) const TAG_SPOTS: u8 = 0;
pub(crate) const TAG_SURFACES: u8 = 1;
pub(crate) const TAG_FILAMENTS: u8 = 2;
pub(crate) const TAG_CELLS: u8 = 3;
pub(crate) const TAG_SPINES: u8 = 4;

impl Encode for Project {
    fn encode(&self, writer: &mut Encoder<'_>) {
        self.shape.encode(writer);
        self.source.encode(writer);
        self.fingerprint.encode(writer);
        self.scene.encode(writer);
        self.measure.encode(writer);
        self.view.encode(writer);
        self.animations.encode(writer);
        self.views.encode(writer);
        self.panes.encode(writer);
        self.figure.encode(writer);
        self.localizations.encode(writer);
    }
}

impl Encode for grana_figure::Figure {
    fn encode(&self, writer: &mut Encoder<'_>) {
        writer.string(&self.title);
        writer.u8(self.columns);
        writer.count(self.panels.len());
        for panel in &self.panels {
            writer.string(&panel.title);
            match &panel.kind {
                grana_figure::PanelKind::View { view } => {
                    writer.u8(0);
                    writer.string(view);
                }
                grana_figure::PanelKind::Plot => writer.u8(1),
                grana_figure::PanelKind::Comparison {
                    metric,
                    axis,
                    group,
                    key,
                } => {
                    writer.u8(2);
                    for value in [metric, group, key] {
                        match value {
                            Some(text) => {
                                writer.bool(true);
                                writer.string(text);
                            }
                            None => writer.bool(false),
                        }
                    }
                    writer.u8(axis.index() as u8);
                }
                grana_figure::PanelKind::Note { text } => {
                    writer.u8(3);
                    writer.string(text);
                }
            }
        }
        writer.bool(self.scale.enabled);
        match self.scale.length {
            Some(length) => {
                writer.bool(true);
                writer.f32(length);
            }
            None => writer.bool(false),
        }
        writer.bool(self.legend.enabled);
    }
}

impl Encode for Animations {
    fn encode(&self, writer: &mut Encoder<'_>) {
        writer.count(self.len());
        for entry in self.entries() {
            writer.string(entry.name());
            entry.timeline().encode(writer);
        }
        writer.count(self.current_index());
    }
}

impl Encode for Pane {
    fn encode(&self, writer: &mut Encoder<'_>) {
        self.view.encode(writer);
    }
}

impl Encode for NamedView {
    fn encode(&self, writer: &mut Encoder<'_>) {
        writer.string(&self.name);
        self.view.encode(writer);
        writer.u32(self.time);
        self.presentation.encode(writer);
    }
}

impl Encode for Presentation {
    fn encode(&self, writer: &mut Encoder<'_>) {
        self.channels().to_vec().encode(writer);
        writer.count(self.selected());
        self.shading().encode(writer);
        writer.f32(self.exposure());
        self.clip().encode(writer);
    }
}

impl Encode for Fingerprint {
    fn encode(&self, writer: &mut Encoder<'_>) {
        for byte in self.bytes() {
            writer.u8(byte);
        }
    }
}

impl Encode for DerivedSpec {
    fn encode(&self, writer: &mut Encoder<'_>) {
        writer.u32(self.source() as u32);
        writer.string(self.name());
        for value in self.tint() {
            writer.f32(value);
        }
        writer.f32(self.intensity().min());
        writer.f32(self.intensity().max());
        match self.operation() {
            grana_scene::Operation::Mask { set } => {
                writer.u8(0);
                writer.u64(set.raw());
            }
            grana_scene::Operation::Restore(restore) => {
                writer.u8(1);
                match restore.psf() {
                    grana_optics::Psf::Theoretical(params) => {
                        writer.u8(0);
                        for value in [
                            params.numerical_aperture(),
                            params.wavelength(),
                            params.immersion(),
                            params.sample(),
                            params.depth(),
                        ] {
                            writer.f32(value);
                        }
                    }
                    grana_optics::Psf::Measured(psf) => {
                        writer.u8(1);
                        for value in [psf.spacing().x(), psf.spacing().y(), psf.spacing().z()] {
                            writer.f32(value);
                        }
                        for value in psf.dims() {
                            writer.u32(value);
                        }
                        writer.u32(psf.layers());
                        for kernel in psf.kernels() {
                            for value in kernel.values() {
                                writer.f32(*value);
                            }
                        }
                    }
                }
                writer.u32(restore.iterations());
            }
            grana_scene::Operation::Smooth(smooth) => {
                writer.u8(2);
                writer.f32(smooth.sigma());
            }
            grana_scene::Operation::Threshold(threshold) => {
                writer.u8(11);
                writer.f32(threshold.threshold());
            }
            grana_scene::Operation::Median(median) => {
                writer.u8(12);
                writer.f32(median.radius());
            }
            grana_scene::Operation::Morphology(morphology) => {
                writer.u8(13);
                writer.u8(morphology.kind().code());
                writer.f32(morphology.radius());
            }
            grana_scene::Operation::Enhance(enhancement) => {
                writer.u8(14);
                writer.u8(enhancement.kind().code());
                writer.f32(enhancement.sigma());
            }
            grana_scene::Operation::Background(background) => {
                writer.u8(3);
                writer.f32(background.radius());
            }
            grana_scene::Operation::Ratio(ratio) => {
                writer.u8(4);
                writer.u32(ratio.denominator() as u32);
            }
            grana_scene::Operation::Bleach => {
                writer.u8(5);
            }
            grana_scene::Operation::Linear(linear) => {
                writer.u8(6);
                writer.u32(linear.terms().len() as u32);
                for term in linear.terms() {
                    writer.u32(term.channel() as u32);
                    writer.f32(term.coefficient());
                }
                writer.f32(linear.offset());
            }
            grana_scene::Operation::Stain(stain) => {
                writer.u8(15);
                writer.u8(stain.kind().code());
                for channel in stain.channels() {
                    writer.u32(channel as u32);
                }
            }
            grana_scene::Operation::Boolean(boolean) => {
                writer.u8(7);
                writer.u8(boolean.operator().code());
                writer.u32(boolean.channels().len() as u32);
                for channel in boolean.channels() {
                    writer.u32(*channel as u32);
                }
            }
            grana_scene::Operation::Plugin(plugin) => {
                writer.u8(8);
                writer.string(plugin.pinned().name());
                writer.string(&plugin.pinned().digest().hex());
                writer.u32(plugin.params().len() as u32);
                for param in plugin.params() {
                    writer.f32(*param);
                }
            }
            grana_scene::Operation::Distance(distance) => {
                writer.u8(10);
                writer.f32(distance.max_distance());
                match distance.set() {
                    Some(set) => {
                        writer.bool(true);
                        writer.u64(set.raw());
                    }
                    None => writer.bool(false),
                }
            }
            grana_scene::Operation::PixelClassifier(classifier) => {
                writer.u8(9);
                writer.u32(classifier.channels().len() as u32);
                for channel in classifier.channels() {
                    writer.u32(*channel as u32);
                }
                classifier.sigma().encode(writer);
                classifier.classes().to_vec().encode(writer);
                writer.count(classifier.target());
                writer.u32(classifier.strokes().len() as u32);
                for stroke in classifier.strokes() {
                    writer.u32(stroke.frame());
                    writer.u8(stroke.class().code());
                    writer.bool(stroke.is_correction());
                    writer.f32(stroke.radius());
                    writer.u32(stroke.points().len() as u32);
                    for point in stroke.points() {
                        for value in point {
                            writer.f32(*value);
                        }
                    }
                }
                match classifier.model() {
                    Some(model) => {
                        writer.bool(true);
                        model.mean().to_vec().encode(writer);
                        model.scale().to_vec().encode(writer);
                        model.weights().to_vec().encode(writer);
                        model.bias().to_vec().encode(writer);
                        writer.count(model.counts().len());
                        for count in model.counts() {
                            writer.count(*count);
                        }
                        writer.f32(model.accuracy());
                    }
                    None => writer.bool(false),
                }
                writer.u8(classifier.output().code());
            }
        }
    }
}

impl Encode for Shape {
    fn encode(&self, writer: &mut Encoder<'_>) {
        for value in self.extent {
            writer.u32(value);
        }
        for value in self.spacing {
            writer.f32(value);
        }
        writer.u8(self.calibration.index());
        writer.f32(self.frame_interval);
    }
}

impl Encode for Source {
    fn encode(&self, writer: &mut Encoder<'_>) {
        match self {
            Self::Synthetic { name } => {
                writer.u8(0);
                writer.string(name);
            }
            Self::File {
                name,
                path,
                series,
                group,
                selection,
                spacing,
                time_pages,
            } => {
                writer.u8(1);
                writer.string(name);
                path.encode(writer);
                writer.u32(u32::try_from(*series).expect("a series index fits a project"));
                group.encode(writer);
                selection.encode(writer);
                encode_spacing(*spacing, writer);
                writer.bool(*time_pages);
            }
            Self::Remote {
                name,
                url,
                series,
                group,
                selection,
                spacing,
            } => {
                writer.u8(2);
                writer.string(name);
                writer.string(url);
                writer.u32(u32::try_from(*series).expect("a series index fits a project"));
                group.encode(writer);
                selection.encode(writer);
                encode_spacing(*spacing, writer);
            }
        }
    }
}

fn encode_spacing(spacing: Option<[f32; 3]>, writer: &mut Encoder<'_>) {
    match spacing {
        Some(values) => {
            writer.bool(true);
            for value in values {
                writer.f32(value);
            }
        }
        None => writer.bool(false),
    }
}

impl Encode for ViewState {
    fn encode(&self, writer: &mut Encoder<'_>) {
        self.camera.encode(writer);
        self.timeline.encode(writer);
        self.export.encode(writer);
    }
}

impl Encode for Export {
    fn encode(&self, writer: &mut Encoder<'_>) {
        writer.u32(self.image);
        writer.u32(self.movie);
        writer.bool(self.transparent);
    }
}

impl Encode for Timeline {
    fn encode(&self, writer: &mut Encoder<'_>) {
        writer.u32(self.fps());
        writer.f32(self.duration());
        self.keys().encode(writer);
    }
}

impl Encode for Keyframe {
    fn encode(&self, writer: &mut Encoder<'_>) {
        writer.f32(self.at);
        writer.u32(self.time);
        self.camera.encode(writer);
        self.look.encode(writer);
    }
}

impl Encode for Look {
    fn encode(&self, writer: &mut Encoder<'_>) {
        writer.count(self.channels().len());
        for channel in self.channels() {
            writer.bool(channel.enabled());
            writer.f32(channel.opacity());
            match channel.gamma() {
                Some(gamma) => {
                    writer.bool(true);
                    writer.f32(gamma);
                }
                None => writer.bool(false),
            }
            match channel.window() {
                Some(window) => {
                    writer.bool(true);
                    window.encode(writer);
                }
                None => writer.bool(false),
            }
        }
        writer.count(self.sets().len());
        for set in self.sets() {
            writer.string(set.key());
            writer.bool(set.visible());
            writer.f32(set.opacity());
        }
        match self.exposure() {
            Some(exposure) => {
                writer.bool(true);
                writer.f32(exposure);
            }
            None => writer.bool(false),
        }
        match self.clip() {
            Some(clip) => {
                writer.bool(true);
                clip.encode(writer);
            }
            None => writer.bool(false),
        }
    }
}

impl Encode for CameraState {
    fn encode(&self, writer: &mut Encoder<'_>) {
        for value in self.pivot {
            writer.f32(value);
        }
        writer.f32(self.yaw);
        writer.f32(self.pitch);
        writer.f32(self.distance);
        writer.f32(self.fov_y);
        writer.u8(self.projection.index() as u8);
        writer.f32(self.aperture);
        writer.f32(self.focus);
        match self.slice {
            Some(slice) => {
                writer.bool(true);
                writer.u8(slice.axis() as u8);
                for value in slice.right().to_array() {
                    writer.f32(value);
                }
                for value in slice.up().to_array() {
                    writer.f32(value);
                }
                writer.f32(slice.step());
            }
            None => writer.bool(false),
        }
    }
}

impl Encode for SceneState {
    fn encode(&self, writer: &mut Encoder<'_>) {
        self.channels().encode(writer);
        self.derived().encode(writer);
        writer.count(self.selected());
        self.shading().encode(writer);
        writer.f32(self.exposure());
        self.region().encode(writer);
        self.clip().encode(writer);
        writer.u64(self.mask().unwrap_or(0));
        writer.f32(self.mask_radius());
        match self.mask_filter() {
            Some(filter) => {
                writer.bool(true);
                writer.u64(filter.target().raw());
                writer.i32(filter.shift());
                writer.u8(filter.field().index());
                for value in filter.range() {
                    writer.f64(value);
                }
            }
            None => writer.bool(false),
        }
        writer.u32(self.time());
        self.sets().encode(writer);
        self.coloc().encode(writer);
        self.drifts().encode(writer);
        self.registration().encode(writer);
        self.annotations().encode(writer);
        self.profiles().encode(writer);
        self.distance_profiles().encode(writer);
        writer.u8(self.calibration().index());
    }
}

impl Encode for DistanceProfileEntry {
    fn encode(&self, writer: &mut Encoder<'_>) {
        writer.u64(self.set().raw());
        let profile = self.profile();
        writer.f32(profile.bin_width());
        writer.count(profile.names().len());
        for name in profile.names() {
            writer.string(name);
        }
        for bins in [profile.inside(), profile.outside()] {
            writer.count(bins.len());
            for bin in bins {
                for stat in bin.stats() {
                    writer.u64(stat.voxels());
                    writer.f64(stat.mean());
                    writer.f64(stat.deviation());
                }
            }
        }
    }
}

impl Encode for MorphProfile {
    fn encode(&self, writer: &mut Encoder<'_>) {
        writer.u64(self.set().raw());
        writer.u32(self.object().raw());
        writer.u32(self.frame());
        match self.axis() {
            MorphAxis::Principal => writer.u8(0),
            MorphAxis::X => writer.u8(1),
            MorphAxis::Y => writer.u8(2),
            MorphAxis::Z => writer.u8(3),
            MorphAxis::Custom(direction) => {
                writer.u8(4);
                for value in direction {
                    writer.f32(value);
                }
            }
        }
        for value in self.direction() {
            writer.f32(value);
        }
        for value in self.start() {
            writer.f32(value);
        }
        writer.f32(self.length());
        writer.count(self.samples().len());
        for sample in self.samples() {
            writer.f32(sample.offset());
            writer.f32(sample.width());
            writer.f32(sample.area());
            writer.f32(sample.perimeter());
        }
        writer.count(self.station());
        writer.count(self.contours().len());
        for contour in self.contours() {
            writer.count(contour.len());
            for point in contour {
                writer.f32(point[0]);
                writer.f32(point[1]);
            }
        }
    }
}

impl Encode for AnnotationState {
    fn encode(&self, writer: &mut Encoder<'_>) {
        self.entries.encode(writer);
        for count in self.counts {
            writer.u32(count);
        }
    }
}

impl Encode for Annotation {
    fn encode(&self, writer: &mut Encoder<'_>) {
        writer.string(self.name());
        writer.bool(self.visible());
        match self.frame() {
            Some(frame) => {
                writer.u8(1);
                writer.u32(frame);
            }
            None => writer.u8(0),
        }
        self.kind().encode(writer);
        match self.profile() {
            Some(profile) => {
                writer.u8(1);
                writer.u32(profile.context().frame());
                writer.u64(profile.context().digest());
                writer.f32(profile.spacing());
                writer.count(profile.names().len());
                for name in profile.names() {
                    writer.string(name);
                }
                writer.count(profile.samples().len());
                for sample in profile.samples() {
                    writer.f32(sample.offset());
                    for value in sample.values() {
                        writer.f32(*value);
                    }
                }
            }
            None => writer.u8(0),
        }
        match self.kymograph() {
            Some(kymograph) => {
                writer.u8(1);
                writer.f32(kymograph.spacing());
                writer.count(kymograph.names().len());
                for name in kymograph.names() {
                    writer.string(name);
                }
                writer.count(kymograph.frame_count());
                for time in 0..kymograph.frame_count() {
                    let context = kymograph
                        .context(time)
                        .expect("a kymograph frame names its context");
                    writer.u32(context.frame());
                    writer.u64(context.digest());
                    let samples = kymograph
                        .samples(time)
                        .expect("a kymograph frame holds its samples");
                    writer.count(samples.len());
                    for sample in samples {
                        writer.f32(sample.offset());
                        for value in sample.values() {
                            writer.f32(*value);
                        }
                    }
                }
            }
            None => writer.u8(0),
        }
    }
}

impl Encode for AnnotationKind {
    fn encode(&self, writer: &mut Encoder<'_>) {
        writer.u8(self.tag().index() as u8);
        if let Some(vertices) = self.vertices() {
            writer.count(vertices.len());
            for vertex in vertices {
                for value in vertex {
                    writer.f32(*value);
                }
            }
            return;
        }
        for value in self.anchor() {
            writer.f32(value);
        }
        if let Some(first) = self.first() {
            for value in first {
                writer.f32(value);
            }
        }
        if let Some(end) = self.end() {
            for value in end {
                writer.f32(value);
            }
        }
    }
}

impl Encode for Registration {
    fn encode(&self, writer: &mut Encoder<'_>) {
        writer.u32(self.reference() as u32);
        writer.count(self.warps().len());
        for warp in self.warps() {
            warp.encode(writer);
        }
    }
}

impl Encode for Drifts {
    fn encode(&self, writer: &mut Encoder<'_>) {
        writer.count(self.len());
        for drift in self.held() {
            drift.encode(writer);
        }
    }
}

impl Encode for Drift {
    fn encode(&self, writer: &mut Encoder<'_>) {
        writer.u32(self.channel() as u32);
        writer.u32(self.reference());
        writer.count(self.warps().len());
        for warp in self.warps() {
            warp.encode(writer);
        }
    }
}

impl Encode for Warp {
    fn encode(&self, writer: &mut Encoder<'_>) {
        match self {
            Self::Shift(offset) => {
                writer.u8(0);
                for value in offset {
                    writer.f32(*value);
                }
            }
            Self::Affine(matrix, offset) => {
                writer.u8(2);
                for value in matrix.iter().flatten().chain(offset.iter()) {
                    writer.f32(*value);
                }
            }
            Self::Field(grid) => {
                writer.u8(1);
                for value in grid.dims() {
                    writer.u32(value);
                }
                for value in grid.origin() {
                    writer.f32(value);
                }
                for value in grid.step() {
                    writer.f32(value);
                }
                writer.count(grid.values().len());
                for value in grid.values() {
                    for component in value {
                        writer.f32(*component);
                    }
                }
                writer.u8(grid.interpolation().code());
            }
        }
    }
}

impl Encode for ChannelState {
    fn encode(&self, writer: &mut Encoder<'_>) {
        writer.bool(self.enabled());
        writer.f32(self.opacity());
        writer.u8(self.projection().index() as u8);
        self.window().encode(writer);
        match self.tint() {
            Some(tint) => {
                writer.bool(true);
                for value in tint {
                    writer.f32(value);
                }
            }
            None => writer.bool(false),
        }
        match self.transfer() {
            Some(transfer) => {
                writer.bool(true);
                transfer.encode(writer);
            }
            None => writer.bool(false),
        }
        writer.f32(self.gamma());
        writer.bool(self.equalized());
    }
}

impl Encode for TransferFunction {
    fn encode(&self, writer: &mut Encoder<'_>) {
        match self {
            Self::Ramp { stops } => {
                writer.u8(0);
                stops.encode(writer);
            }
            Self::Table { colors } => {
                writer.u8(1);
                writer.count(colors.len());
                for color in colors {
                    for value in color {
                        writer.f32(*value);
                    }
                }
            }
            Self::Identity => writer.u8(2),
        }
    }
}

impl Encode for Stop {
    fn encode(&self, writer: &mut Encoder<'_>) {
        writer.f32(self.position());
        for value in self.color() {
            writer.f32(value);
        }
        writer.f32(self.opacity());
    }
}

impl Encode for Shading {
    fn encode(&self, writer: &mut Encoder<'_>) {
        writer.f32(self.ambient);
        writer.f32(self.diffuse);
        writer.f32(self.shadows);
        writer.f32(self.azimuth);
        writer.f32(self.elevation);
    }
}

impl Encode for Intensity {
    fn encode(&self, writer: &mut Encoder<'_>) {
        writer.f32(self.min());
        writer.f32(self.max());
    }
}

impl Encode for Region {
    fn encode(&self, writer: &mut Encoder<'_>) {
        for value in self.center().to_array() {
            writer.f32(value);
        }
        for index in 0..3 {
            for value in self.axis(index).to_array() {
                writer.f32(value);
            }
        }
        for value in self.half().to_array() {
            writer.f32(value);
        }
        writer.bool(self.enabled());
    }
}

impl Encode for Clip {
    fn encode(&self, writer: &mut Encoder<'_>) {
        let (normal, offset) = self.parts();
        for value in normal {
            writer.f32(value);
        }
        writer.f32(offset);
    }
}

impl Encode for SetState {
    fn encode(&self, writer: &mut Encoder<'_>) {
        writer.u64(self.id());
        writer.u8(self.kind().index() as u8);
        writer.string(self.key().as_str());
        writer.string(self.name());
        writer.count(self.channel());
        for value in self.color() {
            writer.f32(value);
        }
        writer.bool(self.visible());
        writer.bool(self.labels());
        self.label().encode(writer);
        writer.count(self.hidden().len());
        for ids in self.hidden().iter() {
            ids.encode(writer);
        }
        writer.f32(self.opacity());
        writer.f32(self.material().roughness());
        writer.f32(self.material().metallic());
        self.params().encode(writer);
        self.track_style().encode(writer);
        self.tracks().encode(writer);
        self.object_color().encode(writer);
        self.track_color().encode(writer);
        self.classifier().encode(writer);
        self.grouping().encode(writer);
        self.object_coloc().encode(writer);
        self.label_export().encode(writer);
        self.localization().encode(writer);
        self.alignment().encode(writer);
        self.detection_mask().encode(writer);
        writer.count(self.meshes().len());
        for format in self.meshes() {
            writer.u8(match format {
                grana_geometry::export::Format::Obj => 0,
                grana_geometry::export::Format::Stl => 1,
                grana_geometry::export::Format::Glb => 2,
            });
        }
        writer.count(self.track_exports().len());
        for export in self.track_exports() {
            writer.u8(export.index());
        }
        writer.bool(self.spatialdata());
        self.seeds().encode(writer);
        self.frames().encode(writer);
        self.relations().encode(writer);
        self.provenance().encode(writer);
        writer.u32(self.version());
        self.curation().encode(writer);
        self.visibility().encode(writer);
        writer.count(self.external().len());
        for column in self.external() {
            column.encode(writer);
        }
        writer.count(self.formulas().len());
        for formula in self.formulas() {
            writer.string(formula.label());
            writer.string(formula.key());
            writer.string(formula.expression());
        }
    }
}

impl Encode for ExternalColumn {
    fn encode(&self, writer: &mut Encoder<'_>) {
        writer.string(self.label());
        writer.string(self.key());
        if let Some(categories) = self.categories() {
            writer.u8(1);
            writer.count(categories.len());
            for category in categories {
                writer.string(category);
            }
            let codes = self
                .code_values()
                .expect("a categorical column lists its codes");
            writer.count(codes.len());
            for (id, code) in codes {
                writer.u32(id.raw());
                writer.u32(*code);
            }
        } else {
            writer.u8(0);
            writer.u8(unit_tag(self.unit()));
            let values = self.numbers().expect("a numeric column lists its values");
            writer.count(values.len());
            for (id, value) in values {
                writer.u32(id.raw());
                writer.f64(*value);
            }
        }
    }
}

fn unit_tag(unit: Unit) -> u8 {
    match unit {
        Unit::Count => 0,
        Unit::Percent => 1,
        Unit::Second => 2,
        Unit::Micrometer => 3,
        Unit::SquareMicrometer => 4,
        Unit::CubicMicrometer => 5,
        Unit::MicrometerPerSecond => 6,
        Unit::SquareMicrometerPerSecond => 7,
        Unit::Voxel => 8,
        Unit::SquareVoxel => 9,
        Unit::CubicVoxel => 10,
        Unit::VoxelPerSecond => 11,
        Unit::SquareVoxelPerSecond => 12,
        Unit::MicrometerInverse => 13,
        Unit::VoxelInverse => 14,
        Unit::MicrometerPerSecondSquared => 15,
        Unit::VoxelPerSecondSquared => 16,
    }
}

impl Encode for grana_measure::Mask {
    fn encode(&self, writer: &mut Encoder<'_>) {
        writer.count(self.rows());
        for word in self.words() {
            writer.u64(*word);
        }
    }
}

impl Encode for Visibility {
    fn encode(&self, writer: &mut Encoder<'_>) {
        match self {
            Self::All => writer.u8(0),
            Self::Objects(ids) => {
                writer.u8(1);
                ids.encode(writer);
            }
            Self::Tracks(ids) => {
                writer.u8(2);
                ids.encode(writer);
            }
            Self::Molecules { mask, rows } => {
                writer.u8(3);
                mask.encode(writer);
                writer.count(rows.len());
                let mut entries = rows.iter().collect::<Vec<_>>();
                entries.sort_unstable_by_key(|(group, _)| **group);
                for (group, row) in entries {
                    writer.u32(*group);
                    writer.u32(*row);
                }
            }
        }
    }
}

impl Encode for LabelExport {
    fn encode(&self, writer: &mut Encoder<'_>) {
        writer.string(self.path());
        writer.u32(self.frames());
        writer.u32(self.labels());
    }
}

impl Encode for LocalizationSource {
    fn encode(&self, writer: &mut Encoder<'_>) {
        writer.f32(self.pixel());
        writer.u32(self.width());
        writer.u32(self.height());
        writer.bool(self.volume());
        writer.bool(self.photons());
        writer.bool(self.group_colored());
        let spec = self.spec();
        writer.u32(spec.frames()[0]);
        writer.u32(spec.frames()[1]);
        writer.f32(spec.pixel());
        writer.f32(spec.blur());
        writer.f32(spec.depth());
        let filter = spec.filter();
        writer.f32(filter.photons());
        writer.f32(filter.precision());
        let clusters = self.clusters();
        writer.f32(clusters.radius());
        writer.u32(clusters.dark());
        writer.u32(clusters.minimum());
        writer.bool(self.projected());
        writer.bool(self.clustered());
    }
}

impl Encode for Alignment {
    fn encode(&self, writer: &mut Encoder<'_>) {
        writer.u32(self.channel() as u32);
        self.drift().encode(writer);
        self.registration().encode(writer);
    }
}

impl Encode for Curation {
    fn encode(&self, writer: &mut Encoder<'_>) {
        writer.count(self.removed().len());
        for frame in self.removed() {
            encode_anchors(frame, writer);
        }
        writer.count(self.hidden().len());
        for frame in self.hidden() {
            encode_anchors(frame, writer);
        }
        writer.count(self.edits().len());
        for edit in self.edits() {
            edit.encode(writer);
        }
    }
}

fn encode_anchors(anchors: &[grana_scene::ObjectAnchor], writer: &mut Encoder<'_>) {
    writer.count(anchors.len());
    for anchor in anchors {
        for value in anchor.position() {
            writer.f32(value);
        }
        for value in anchor.bounds().min() {
            writer.f32(value);
        }
        for value in anchor.bounds().max() {
            writer.f32(value);
        }
    }
}

impl Encode for TrackEdit {
    fn encode(&self, writer: &mut Encoder<'_>) {
        match self {
            Self::Cut(node) => {
                writer.u8(0);
                encode_node(*node, writer);
            }
            Self::Join { source, target } => {
                writer.u8(1);
                encode_node(*source, writer);
                encode_node(*target, writer);
            }
            Self::Divide {
                parent,
                first,
                second,
            } => {
                writer.u8(2);
                encode_node(*parent, writer);
                encode_node(*first, writer);
                encode_node(*second, writer);
            }
            Self::Reparent { child, parent } => {
                writer.u8(3);
                encode_node(*child, writer);
                encode_node(*parent, writer);
            }
            Self::Merge {
                first,
                second,
                child,
            } => {
                writer.u8(5);
                encode_node(*first, writer);
                encode_node(*second, writer);
                encode_node(*child, writer);
            }
            Self::Detach { child } => {
                writer.u8(4);
                encode_node(*child, writer);
            }
        }
    }
}

fn encode_node(node: TrackAnchor, writer: &mut Encoder<'_>) {
    writer.u32(node.time());
    writer.u32(node.id().raw());
    for value in node.position() {
        writer.f32(value);
    }
}

impl Encode for Provenance {
    fn encode(&self, writer: &mut Encoder<'_>) {
        match self {
            Self::Detection => writer.u8(0),
            Self::Traced { channel } => {
                writer.u8(10);
                writer.count(*channel);
            }
            Self::Segmented { params } => {
                writer.u8(6);
                writer.f32(params.foreground_threshold());
                writer.f32(params.density_threshold());
                writer.f32(params.minimum_volume());
                writer.f32(params.scale());
            }
            Self::Filtered { source, criteria } => {
                writer.u8(1);
                writer.u64(source.raw());
                criteria.encode(writer);
            }
            Self::Copied { source } => {
                writer.u8(2);
                writer.u64(source.raw());
            }
            Self::Edited { source, edits } => {
                writer.u8(7);
                writer.u64(source.raw());
                writer.count(edits.len());
                for edit in edits {
                    writer.u32(edit.frame());
                    writer.u8(edit.kind().index() as u8);
                    encode_anchors(edit.anchors(), writer);
                }
            }
            Self::Merged { parts } => {
                writer.u8(3);
                parts.encode(writer);
            }
            Self::Imported { label } => {
                writer.u8(4);
                writer.string(label);
            }
            Self::Interop { file, related } => {
                writer.u8(5);
                writer.string(file);
                writer.count(related.len());
                for path in related {
                    writer.string(path);
                }
            }
            Self::Localized { params } => {
                writer.u8(16);
                writer.f32(params.diameter());
                writer.f32(params.contrast());
            }
            Self::Attached { file, intensities } => {
                writer.u8(9);
                writer.string(file);
                writer.u8(intensities.index());
            }
            Self::Transformed {
                source,
                pinned,
                params,
            } => {
                writer.u8(11);
                writer.u64(source.raw());
                writer.string(pinned.name());
                writer.string(&pinned.digest().hex());
                writer.u32(params.len() as u32);
                for param in params {
                    writer.f32(*param);
                }
            }
            Self::Masked { source, strokes } => {
                writer.u8(8);
                writer.u64(source.raw());
                writer.count(strokes.len());
                for stroke in strokes {
                    writer.u32(stroke.frame());
                    encode_anchors(std::slice::from_ref(&stroke.anchor()), writer);
                    writer.u8(stroke.tool().index() as u8);
                    writer.u8(stroke.mode().index() as u8);
                    writer.f32(stroke.radius());
                    writer.f32(stroke.tolerance());
                    writer.count(stroke.points().len());
                    for point in stroke.points() {
                        for value in point {
                            writer.f32(*value);
                        }
                    }
                }
            }
            Self::FilamentEdited { source, edits } => {
                writer.u8(12);
                writer.u64(source.raw());
                writer.count(edits.len());
                for edit in edits {
                    writer.u32(edit.frame());
                    writer.u8(edit.kind().index() as u8);
                    match edit.object() {
                        Some(object) => {
                            writer.bool(true);
                            encode_anchors(std::slice::from_ref(&object), writer);
                        }
                        None => writer.bool(false),
                    }
                    match edit.at() {
                        Some(at) => {
                            writer.bool(true);
                            for value in at {
                                writer.f32(value);
                            }
                        }
                        None => writer.bool(false),
                    }
                    match edit.target() {
                        Some(target) => {
                            writer.bool(true);
                            for value in target {
                                writer.f32(value);
                            }
                        }
                        None => writer.bool(false),
                    }
                    match edit.radius() {
                        Some(radius) => {
                            writer.bool(true);
                            writer.f32(radius);
                        }
                        None => writer.bool(false),
                    }
                    writer.count(edit.path().len());
                    for point in edit.path() {
                        for value in point {
                            writer.f32(*value);
                        }
                    }
                }
            }
            Self::Spines { source, edits } => {
                writer.u8(13);
                writer.u64(source.raw());
                writer.count(edits.len());
                for edit in edits {
                    writer.u32(edit.frame());
                    writer.u8(edit.kind().index() as u8);
                    match edit.kind() {
                        SpineEditKind::Add => {
                            for value in edit.base().expect("a spine addition carries a base") {
                                writer.f32(value);
                            }
                            for value in edit.tip().expect("a spine addition carries a tip") {
                                writer.f32(value);
                            }
                            writer.f32(
                                edit.neck_diameter()
                                    .expect("a spine addition carries a neck diameter"),
                            );
                            writer.f32(
                                edit.head_diameter()
                                    .expect("a spine addition carries a head diameter"),
                            );
                        }
                        SpineEditKind::Remove => {
                            encode_anchors(
                                std::slice::from_ref(
                                    &edit.anchor().expect("a spine removal carries an anchor"),
                                ),
                                writer,
                            );
                        }
                        SpineEditKind::Classify => {
                            encode_anchors(
                                std::slice::from_ref(
                                    &edit
                                        .anchor()
                                        .expect("a spine classification carries an anchor"),
                                ),
                                writer,
                            );
                            writer.u8(edit
                                .class()
                                .expect("a spine classification carries a class")
                                .index() as u8);
                        }
                    }
                }
            }
            Self::Boolean {
                operator,
                left,
                right,
            } => {
                writer.u8(15);
                writer.u8(operator.index());
                writer.u64(left.raw());
                writer.u64(right.raw());
            }
            Self::SpotEdited { source, edits } => {
                writer.u8(14);
                writer.u64(source.raw());
                writer.count(edits.len());
                for edit in edits {
                    writer.u32(edit.frame());
                    writer.u8(edit.kind().index() as u8);
                    match edit.kind() {
                        SpotEditKind::Add => {
                            for value in edit.center().expect("a spot addition carries a center") {
                                writer.f32(value);
                            }
                            writer.f32(edit.radius().expect("a spot addition carries a radius"));
                        }
                        SpotEditKind::Move => {
                            encode_anchors(
                                std::slice::from_ref(
                                    &edit.object().expect("a spot move carries an anchor"),
                                ),
                                writer,
                            );
                            for value in edit.center().expect("a spot move carries a center") {
                                writer.f32(value);
                            }
                        }
                        SpotEditKind::Resize => {
                            encode_anchors(
                                std::slice::from_ref(
                                    &edit.object().expect("a spot resize carries an anchor"),
                                ),
                                writer,
                            );
                            writer.f32(edit.radius().expect("a spot resize carries a radius"));
                        }
                    }
                }
            }
        }
    }
}

impl Encode for Criteria {
    fn encode(&self, writer: &mut Encoder<'_>) {
        writer.u8(self.group().index());
        self.filters().encode(writer);
        self.lasso().encode(writer);
    }
}

impl Encode for FilterRange {
    fn encode(&self, writer: &mut Encoder<'_>) {
        writer.string(self.key());
        match self.rule() {
            grana_measure::FilterRule::Range { minimum, maximum } => {
                writer.u8(0);
                writer.f64(*minimum);
                writer.f64(*maximum);
            }
            grana_measure::FilterRule::Categories(codes) => {
                writer.u8(1);
                writer.count(codes.len());
                for code in codes {
                    writer.u32(*code);
                }
            }
        }
    }
}

impl Encode for LassoPath {
    fn encode(&self, writer: &mut Encoder<'_>) {
        writer.string(self.x());
        writer.string(self.y());
        writer.count(self.points().len());
        for point in self.points() {
            writer.f32(point[0]);
            writer.f32(point[1]);
        }
    }
}

impl Encode for Recipe {
    fn encode(&self, writer: &mut Encoder<'_>) {
        writer.string(self.name());
        writer.count(self.channel());
        self.params().encode(writer);
        self.seeds().encode(writer);
        self.curation().encode(writer);
        self.provenance().encode(writer);
    }
}

impl Encode for Seeds {
    fn encode(&self, writer: &mut Encoder<'_>) {
        match self {
            Self::Points(frames) => {
                writer.u8(0);
                writer.count(frames.len());
                for frame in frames {
                    writer.count(frame.len());
                    for seed in frame {
                        for value in seed {
                            writer.f32(*value);
                        }
                    }
                }
            }
            Self::Source(source) => {
                writer.u8(1);
                writer.u64(source.raw());
            }
        }
    }
}

impl Encode for RelationState {
    fn encode(&self, writer: &mut Encoder<'_>) {
        writer.u64(self.target());
        writer.i32(self.shift());
        writer.string(self.key());
        self.frames().encode(writer);
    }
}

impl Encode for RelationFrame {
    fn encode(&self, writer: &mut Encoder<'_>) {
        self.sources().encode(writer);
        self.targets().encode(writer);
        for source in self.sources().as_slice() {
            let reading = self
                .reading(*source)
                .expect("a relation frame reads every object it names");
            writer.f32(reading.distance());
            writer.f32(reading.center());
            writer.f32(reading.inside());
            writer.f32(reading.contact());
            writer.u32(reading.overlapping());
            writer.u32(reading.partner().map_or(0, grana_object::ObjectId::raw));
        }
        writer.count(self.pairs().len());
        for pair in self.pairs() {
            writer.u32(pair.source().raw());
            writer.u32(pair.target().raw());
            writer.f32(pair.contact());
            writer.f32(pair.distance());
            writer.f32(pair.inside());
            writer.f32(pair.center());
        }
    }
}

impl Encode for ObjectParams {
    fn encode(&self, writer: &mut Encoder<'_>) {
        writer.u8(self.kind().index() as u8);
        match self {
            Self::Spots(params) => {
                for value in params.diameter().axes() {
                    writer.f32(value);
                }
                writer.f32(params.threshold());
            }
            Self::Surfaces(params) => {
                writer.f32(params.threshold().value());
                for value in params.grain().axes() {
                    writer.f32(value);
                }
                writer.f32(params.split());
                writer.f32(params.min_volume());
                writer.f32(params.opening());
                writer.f32(params.closing());
                writer.f32(params.min_sphericity());
                writer.f32(params.min_mean_intensity());
                writer.bool(params.threshold().is_absolute());
                writer.u8(params.polarity().code());
            }
            Self::Filaments(params) => {
                writer.f32(params.threshold().value());
                writer.f32(params.min_length());
                writer.bool(params.threshold().is_absolute());
                writer.f32(params.min_diameter());
                writer.f32(params.max_diameter());
                writer.u8(params.polarity().code());
            }
            Self::Cells(params) => {
                writer.f32(params.reach());
                for value in params.grain().axes() {
                    writer.f32(value);
                }
            }
            Self::Spines(_) => {}
        }
    }
}

impl Encode for TrackStyle {
    fn encode(&self, writer: &mut Encoder<'_>) {
        let params = self.params();
        for value in params.max_step().axes() {
            writer.f32(value);
        }
        writer.u32(params.max_gap());
        writer.bool(params.division());
        for value in params.division_range().axes() {
            writer.f32(value);
        }
        writer.bool(params.merge());
        for value in params.merge_range().axes() {
            writer.f32(value);
        }
        writer.f32(params.merge_overlap());
        writer.f32(self.thickness());
        writer.bool(self.visible());
    }
}

impl Encode for TrackSet {
    fn encode(&self, writer: &mut Encoder<'_>) {
        writer.f32(self.frame_interval());
        self.tracks().encode(writer);
        self.links().encode(writer);
    }
}

impl Encode for Track {
    fn encode(&self, writer: &mut Encoder<'_>) {
        writer.u32(self.id().raw());
        self.nodes().encode(writer);
    }
}

impl Encode for TrackLink {
    fn encode(&self, writer: &mut Encoder<'_>) {
        writer.u32(self.parent().raw());
        writer.u32(self.child().raw());
        writer.u8(match self.kind() {
            Link::Gap => 0,
            Link::Division => 1,
            Link::Merge => 2,
        });
        match self.confidence() {
            LinkConfidence::Manual => writer.u8(0),
            LinkConfidence::Solved(confidence) => {
                writer.u8(1);
                writer.f64(confidence.value());
            }
        }
    }
}

impl Encode for TrackNode {
    fn encode(&self, writer: &mut Encoder<'_>) {
        writer.u32(self.time());
        writer.u32(self.id().raw());
        for value in self.centroid() {
            writer.f32(value);
        }
    }
}

impl Encode for Palette {
    fn encode(&self, writer: &mut Encoder<'_>) {
        writer.u8(self.index());
    }
}

impl<M: Encode> Encode for ColorState<M> {
    fn encode(&self, writer: &mut Encoder<'_>) {
        self.metric.encode(writer);
        self.palette.encode(writer);
        writer.bool(self.reversed);
        match self.manual {
            Some((minimum, maximum)) => {
                writer.bool(true);
                writer.f32(minimum);
                writer.f32(maximum);
            }
            None => writer.bool(false),
        }
    }
}

impl Encode for Measurement {
    fn encode(&self, writer: &mut Encoder<'_>) {
        match self {
            Self::Position(axis) => {
                writer.u8(0);
                writer.u8(*axis as u8);
            }
            Self::Diameter => writer.u8(1),
            Self::Contrast => writer.u8(2),
            Self::Precision(axis) => {
                writer.u8(21);
                writer.u8(*axis as u8);
            }
            Self::Volume => writer.u8(3),
            Self::Area => writer.u8(4),
            Self::Sphericity => writer.u8(5),
            Self::Voxels => writer.u8(6),
            Self::MaxDiameter => writer.u8(13),
            Self::HullVolume => writer.u8(14),
            Self::Ellipsoid(axis) => {
                writer.u8(15);
                writer.u8(*axis as u8);
            }
            Self::Length => writer.u8(7),
            Self::Branches => writer.u8(8),
            Self::Terminals => writer.u8(9),
            Self::Junctions => writer.u8(10),
            Self::Nodes => writer.u8(11),
            Self::Intensity { channel, statistic } => {
                writer.u8(12);
                writer.count(*channel);
                writer.u8(statistic.index());
            }
            Self::NucleusVolume => writer.u8(16),
            Self::NucleusArea => writer.u8(17),
            Self::NucleusSphericity => writer.u8(18),
            Self::CytoplasmVolume => writer.u8(19),
            Self::NuclearRatio => writer.u8(20),
            Self::Truncated => writer.u8(22),
            Self::BranchDepth => writer.u8(23),
            Self::Strahler => writer.u8(24),
            Self::ShollPeakRadius => writer.u8(25),
            Self::ShollPeakIntersections => writer.u8(26),
            Self::Spines => writer.u8(28),
            Self::SpineDensity => writer.u8(29),
            Self::SpineLength => writer.u8(30),
            Self::SpineHeadDiameter => writer.u8(31),
            Self::SpineNeckDiameter => writer.u8(32),
            Self::SpineType => writer.u8(33),
            Self::InstantSpeed => writer.u8(34),
            Self::InstantAcceleration => writer.u8(35),
            Self::StartDisplacement => writer.u8(36),
            Self::TrackAge => writer.u8(37),
            Self::Generation => writer.u8(38),
            Self::RootTrack => writer.u8(39),
            Self::DivisionFrame => writer.u8(40),
            Self::CellCycle => writer.u8(41),
            Self::Perimeter => writer.u8(27),
        }
    }
}

impl Encode for ColumnKey {
    fn encode(&self, writer: &mut Encoder<'_>) {
        writer.string(self.key());
    }
}

impl Encode for ClassifierState {
    fn encode(&self, writer: &mut Encoder<'_>) {
        self.features.encode(writer);
        self.classes.encode(writer);
        self.mean.encode(writer);
        self.scale.encode(writer);
        self.weights.encode(writer);
        self.bias.encode(writer);
        writer.count(self.counts.len());
        for count in &self.counts {
            writer.count(*count);
        }
        writer.f32(self.accuracy);
        writer.count(self.corrections.len());
        for (object, class) in &self.corrections {
            writer.u32(object.raw());
            writer.u32(*class);
        }
    }
}

impl Encode for Grouping {
    fn encode(&self, writer: &mut Encoder<'_>) {
        match self {
            Self::Threshold(threshold) => {
                writer.u8(0);
                writer.f64(threshold.value());
            }
            Self::Quantile(quantile) => {
                writer.u8(1);
                quantile.measurement().encode(writer);
                writer.u32(quantile.classes());
            }
            Self::Category { column } => {
                writer.u8(2);
                writer.string(column);
            }
            Self::Rules(rules) => {
                writer.u8(3);
                writer.u32(rules.classes().len() as u32);
                for rule in rules.classes() {
                    writer.string(rule.name());
                    writer.string(rule.condition().expression());
                }
                match rules.fallback() {
                    Some(fallback) => {
                        writer.bool(true);
                        writer.string(fallback);
                    }
                    None => writer.bool(false),
                }
            }
        }
    }
}

impl Encode for ChildField {
    fn encode(&self, writer: &mut Encoder<'_>) {
        match self {
            Self::Count => writer.u8(0),
            Self::Stat { metric, statistic } => {
                writer.u8(1);
                metric.encode(writer);
                writer.u8(statistic.index());
            }
        }
    }
}

impl Encode for ChildMetric {
    fn encode(&self, writer: &mut Encoder<'_>) {
        match self {
            Self::Diameter => writer.u8(0),
            Self::Contrast => writer.u8(1),
            Self::Volume => writer.u8(2),
            Self::Area => writer.u8(3),
            Self::Sphericity => writer.u8(4),
            Self::Voxels => writer.u8(5),
            Self::Length => writer.u8(6),
            Self::Branches => writer.u8(7),
            Self::Terminals => writer.u8(8),
            Self::Junctions => writer.u8(9),
            Self::Nodes => writer.u8(10),
            Self::Intensity(channel) => {
                writer.u8(11);
                writer.count(*channel);
            }
            Self::Perimeter => writer.u8(12),
        }
    }
}

impl Encode for grana_scene::Frame {
    fn encode(&self, writer: &mut Encoder<'_>) {
        writer.step();
        match self {
            grana_scene::Frame::Paged { page, .. } => {
                writer.u8(TAG_SPOTS);
                match page.source() {
                    Ok(Some((length, mut source))) => {
                        writer.blob_from(length as usize, &mut source)
                    }
                    Ok(None) => writer.fail("a paged localization frame keeps its bytes"),
                    Err(error) => writer.fail(&error.to_string()),
                }
            }
            grana_scene::Frame::Resident(frame) => match frame.as_ref() {
                ObjectFrame::Spots(set) => {
                    writer.u8(TAG_SPOTS);
                    let page = grana_object::SpotPage::new(std::sync::Arc::clone(set));
                    match usize::try_from(page.stored_bytes()) {
                        Ok(length) => {
                            writer.blob_from_writer(length, &mut |sink| page.encode_to(sink))
                        }
                        Err(_) => writer.fail("the resident spots fit in memory"),
                    }
                }
                ObjectFrame::Surfaces(set) => {
                    writer.u8(TAG_SURFACES);
                    set.encode(writer);
                }
                ObjectFrame::Filaments(set) => {
                    writer.u8(TAG_FILAMENTS);
                    set.encode(writer);
                }
                ObjectFrame::Cells(set) => {
                    writer.u8(TAG_CELLS);
                    set.encode(writer);
                }
                ObjectFrame::Spines(set) => {
                    writer.u8(TAG_SPINES);
                    set.encode(writer);
                }
            },
        }
    }
}

impl Encode for SpineSet {
    fn encode(&self, writer: &mut Encoder<'_>) {
        writer.count(self.level());
        self.ids().encode(writer);
        self.objects().encode(writer);
        writer.step();
        self.write_geometry_blob(writer);
        self.intensities().encode(writer);
        writer.u8(u8::from(!self.sources().is_empty()));
        if !self.sources().is_empty() {
            writer.count(self.sources().len());
            for source in self.sources() {
                writer.u32(*source);
            }
        }
    }
}

impl Encode for SpineStatistics {
    fn encode(&self, writer: &mut Encoder<'_>) {
        writer.u8(self.kind().index() as u8);
        writer.f64(self.length());
        writer.f32(self.head_diameter());
        writer.f32(self.neck_diameter());
        for value in self.centroid() {
            writer.f32(value);
        }
        self.bounds().encode(writer);
    }
}

impl Encode for CellSet {
    fn encode(&self, writer: &mut Encoder<'_>) {
        self.bodies().encode(writer);
        writer.count(self.nuclei().len());
        for nucleus in self.nuclei() {
            nucleus.encode(writer);
        }
        writer.count(self.nucleus_ids().len());
        for id in self.nucleus_ids() {
            writer.u32(id.raw());
        }
    }
}

impl Encode for ObjectIds {
    fn encode(&self, writer: &mut Encoder<'_>) {
        writer.count(self.len());
        for id in self.as_slice() {
            writer.u32(id.raw());
        }
    }
}

impl Encode for TrackIds {
    fn encode(&self, writer: &mut Encoder<'_>) {
        writer.count(self.len());
        for id in self.as_slice() {
            writer.u32(id.raw());
        }
    }
}

impl Encode for SurfaceSet {
    fn encode(&self, writer: &mut Encoder<'_>) {
        writer.count(self.level());
        self.ids().encode(writer);
        self.objects().encode(writer);
        writer.step();
        self.write_geometry_blob(writer);
        self.intensities().encode(writer);
        match self.cuttable() {
            false => writer.u8(0),
            true => {
                writer.u8(1);
                writer.step();
                self.write_topology_blob(writer);
                writer.count(self.leaves().len());
                for leaves in self.leaves() {
                    writer.count(leaves.len());
                    for basin in leaves {
                        writer.u32(*basin);
                    }
                }
                writer.count(self.removed().len());
                for basin in self.removed() {
                    writer.u32(*basin);
                }
            }
        }
        writer.u8(u8::from(!self.sources().is_empty()));
        if !self.sources().is_empty() {
            writer.count(self.sources().len());
            for source in self.sources() {
                writer.u32(*source);
            }
        }
        match self.label_map() {
            None => writer.u8(0),
            Some(labels) => {
                writer.u8(1);
                writer.count(labels.level());
                for value in labels.origin() {
                    writer.u32(value);
                }
                for value in labels.extent() {
                    writer.u32(value);
                }
                writer.u32(labels.slots());
                writer.count(labels.runs().len());
                for run in labels.runs() {
                    for value in run {
                        writer.u32(*value);
                    }
                }
            }
        }
    }
}

impl Encode for SurfaceStatistics {
    fn encode(&self, writer: &mut Encoder<'_>) {
        writer.u64(self.voxel_count());
        writer.f64(self.volume());
        writer.f64(self.area());
        writer.f64(self.enclosed());
        for value in self.centroid() {
            writer.f32(value);
        }
        self.bounds().encode(writer);
        match self.shape() {
            Some(shape) => {
                writer.u8(1);
                for axis in shape.axes() {
                    writer.f64(axis);
                }
                writer.f64(shape.diameter());
                writer.f64(shape.hull_volume());
            }
            None => writer.u8(0),
        }
        writer.u8(u8::from(self.truncation().truncated()));
    }
}

impl Encode for FilamentSet {
    fn encode(&self, writer: &mut Encoder<'_>) {
        writer.count(self.level());
        self.ids().encode(writer);
        self.objects().encode(writer);
        self.skeletons().encode(writer);
        writer.step();
        self.write_geometry_blob(writer);
        self.intensities().encode(writer);
        writer.u8(u8::from(!self.sources().is_empty()));
        if !self.sources().is_empty() {
            writer.count(self.sources().len());
            for source in self.sources() {
                writer.u32(*source);
            }
        }
    }
}

impl Encode for FilamentStatistics {
    fn encode(&self, writer: &mut Encoder<'_>) {
        writer.f64(self.length());
        writer.f64(self.diameter());
        writer.f64(self.volume());
        self.topology().encode(writer);
        for value in self.centroid() {
            writer.f32(value);
        }
        self.bounds().encode(writer);
    }
}

impl Encode for Skeleton {
    fn encode(&self, writer: &mut Encoder<'_>) {
        writer.count(self.nodes().len());
        for node in self.nodes() {
            for value in node {
                writer.f32(*value);
            }
        }
        writer.count(self.edges().len());
        for edge in self.edges() {
            writer.u32(edge[0]);
            writer.u32(edge[1]);
        }
    }
}

impl Encode for FilamentTopology {
    fn encode(&self, writer: &mut Encoder<'_>) {
        writer.u32(self.branches());
        writer.u32(self.terminals());
        writer.u32(self.junctions());
        writer.u32(self.nodes());
    }
}

impl Encode for Bounds {
    fn encode(&self, writer: &mut Encoder<'_>) {
        for value in self.min() {
            writer.f32(value);
        }
        for value in self.max() {
            writer.f32(value);
        }
    }
}

impl Encode for IntensityTable {
    fn encode(&self, writer: &mut Encoder<'_>) {
        writer.count(self.channels());
        writer.count(self.objects());
        for object in 0..self.objects() {
            for channel in 0..self.channels() {
                match self.object(object, channel) {
                    Some(statistics) => {
                        writer.bool(true);
                        statistics.encode(writer);
                    }
                    None => writer.bool(false),
                }
            }
        }
    }
}

impl Encode for SampleStatistics {
    fn encode(&self, writer: &mut Encoder<'_>) {
        writer.f64(self.mean());
        writer.f64(self.minimum());
        writer.f64(self.maximum());
        writer.f64(self.deviation());
        writer.f64(self.sum());
        writer.f64(self.lower_quartile().unwrap_or(f64::NAN));
        writer.f64(self.median().unwrap_or(f64::NAN));
        writer.f64(self.upper_quartile().unwrap_or(f64::NAN));
        writer.f64(self.skewness().unwrap_or(f64::NAN));
        writer.f64(self.kurtosis().unwrap_or(f64::NAN));
    }
}

impl Encode for MeasureState {
    fn encode(&self, writer: &mut Encoder<'_>) {
        self.set.encode(writer);
        self.target.encode(writer);
        writer.u8(self.group.index());
        writer.u8(self.aggregate.index());
        writer.u8(self.scope.index());
        self.filters.encode(writer);
        match &self.lasso {
            Some(lasso) => {
                writer.u8(1);
                lasso.encode(writer);
            }
            None => writer.u8(0),
        }
        match &self.sort {
            Some((column, descending)) => {
                writer.u8(1);
                writer.string(column);
                writer.bool(*descending);
            }
            None => writer.u8(0),
        }
        writer.count(self.columns.len());
        for (column, visible) in &self.columns {
            writer.string(column);
            writer.bool(*visible);
        }
        writer.bool(self.visibility);
        writer.u8(self.view.index());
        match &self.axes {
            Some([x, y]) => {
                writer.u8(1);
                writer.string(x);
                writer.string(y);
            }
            None => writer.u8(0),
        }
        match &self.plugin {
            Some((pinned, params)) => {
                writer.u8(1);
                writer.string(pinned.name());
                writer.string(&pinned.digest().hex());
                writer.u32(params.len() as u32);
                for param in params {
                    writer.f32(*param);
                }
            }
            None => writer.u8(0),
        }
    }
}

impl Encode for ColocState {
    fn encode(&self, writer: &mut Encoder<'_>) {
        self.pair.encode(writer);
        self.results.encode(writer);
        self.settings.encode(writer);
    }
}

impl Encode for ColocResult {
    fn encode(&self, writer: &mut Encoder<'_>) {
        self.thresholds().encode(writer);
        self.series().encode(writer);
    }
}

impl Encode for ColocPair {
    fn encode(&self, writer: &mut Encoder<'_>) {
        writer.count(self.a());
        writer.count(self.b());
    }
}

impl Encode for ColocThresholds {
    fn encode(&self, writer: &mut Encoder<'_>) {
        writer.f64(self.a());
        writer.f64(self.b());
    }
}

impl Encode for ColocSettings {
    fn encode(&self, writer: &mut Encoder<'_>) {
        writer.u32(self.permutations());
        writer.u32(self.block());
        writer.u8(self.precision().index());
    }
}

impl Encode for ColocSeries {
    fn encode(&self, writer: &mut Encoder<'_>) {
        self.pair().encode(writer);
        self.info().encode(writer);
        writer.count(self.bins());
        self.frames().encode(writer);
        self.joint().encode(writer);
        self.significance().encode(writer);
        self.cost().encode(writer);
        self.total().spearman().encode(writer);
        self.total().icq().encode(writer);
        for range in self.ranges() {
            writer.f32(range[0]);
            writer.f32(range[1]);
        }
        writer.count(self.raw_frame_pairs().len());
        for frame in self.raw_frame_pairs() {
            writer.count(frame.len());
            for &(a, b) in frame {
                writer.f32(a);
                writer.f32(b);
            }
        }
    }
}

impl Encode for ColocSeriesInfo {
    fn encode(&self, writer: &mut Encoder<'_>) {
        writer.count(self.level());
        writer.u32(self.stride());
        writer.f32(self.coverage());
        self.mask().encode(writer);
    }
}

impl Encode for ColocSignificance {
    fn encode(&self, writer: &mut Encoder<'_>) {
        writer.f64(self.p());
        writer.u32(self.randomizations());
    }
}

impl Encode for ColocCost {
    fn encode(&self, writer: &mut Encoder<'_>) {
        writer.u64(self.voxels());
        writer.u32(self.randomizations());
        writer.u64(self.blocks());
    }
}

impl Encode for ColocFrame {
    fn encode(&self, writer: &mut Encoder<'_>) {
        self.moments().encode(writer);
        self.raw().encode(writer);
        self.a_by_b().encode(writer);
        self.b_by_a().encode(writer);
        self.spearman().encode(writer);
        self.icq().encode(writer);
    }
}

impl Encode for ColocJoint {
    fn encode(&self, writer: &mut Encoder<'_>) {
        self.frames().encode(writer);
    }
}

impl Encode for ColocCell {
    fn encode(&self, writer: &mut Encoder<'_>) {
        writer.u32(self.cell());
        writer.u64(self.count());
    }
}

impl Encode for ColocMoments {
    fn encode(&self, writer: &mut Encoder<'_>) {
        writer.u64(self.voxels());
        for value in self.sums() {
            writer.f64(value);
        }
    }
}

impl Encode for ObjectColocValue {
    fn encode(&self, writer: &mut Encoder<'_>) {
        writer.u64(self.voxels());
        for value in self.sums() {
            writer.f64(value);
        }
        self.spearman().encode(writer);
        self.icq().encode(writer);
    }
}

impl Encode for ObjectColoc {
    fn encode(&self, writer: &mut Encoder<'_>) {
        self.pair().encode(writer);
        writer.count(self.level());
        self.frames().encode(writer);
    }
}

impl<T: Encode> Encode for [T] {
    fn encode(&self, writer: &mut Encoder<'_>) {
        writer.count(self.len());
        for value in self {
            value.encode(writer);
        }
    }
}

impl<T: Encode> Encode for Vec<T> {
    fn encode(&self, writer: &mut Encoder<'_>) {
        self.as_slice().encode(writer);
    }
}

impl<T: Encode> Encode for Option<T> {
    fn encode(&self, writer: &mut Encoder<'_>) {
        match self {
            Some(value) => {
                writer.bool(true);
                value.encode(writer);
            }
            None => writer.bool(false),
        }
    }
}
