use glam::Vec2;
use grana_animation::Timeline;
use grana_display::SurfaceSize;
use grana_editor::{ExportTab, Message, Panel, Panes, Workspace};
use grana_gpu::Headless;
use grana_scene::{Dataset, Measure, ObjectKind, Revision, Scene};
use grana_session::{
    Access, Export, HistoryView, IoView, Localizations, SeriesView, SessionView, StoreView,
};
use grana_ui::Ui;
use grana_volume::{
    Calibration, ChannelInfo, Extent, Level, Pyramid, Spacing, Statistics, VoxelFormat,
};

const SIZE: [u32; 2] = [1440, 900];

fn scene() -> Scene {
    let level = Level::new(Extent::new(16, 16, 4), Spacing::new(1.0, 1.0, 1.0));
    let channel = ChannelInfo::new(
        "Channel 1",
        [1.0, 0.0, 0.0],
        Statistics::empty(),
        VoxelFormat::U8,
    );
    let pyramid = Pyramid::new(vec![level], 1, vec![channel], 2, 1.0, Calibration::Declared);
    let mut scene = Scene::new(Dataset::synthetic("test", pyramid));
    scene.add_object(ObjectKind::Surfaces, 0);
    scene
}

struct Fixture {
    scene: Scene,
    measure: Measure,
    timeline: Timeline,
    animations: grana_animation::Animations,
    localizations: Localizations,
}

impl Fixture {
    fn new() -> Self {
        Self {
            scene: scene(),
            measure: Measure::new(),
            timeline: Timeline::default(),
            animations: grana_animation::Animations::default(),
            localizations: Localizations::default(),
        }
    }

    fn view<'a>(&'a self, io: IoView<'a>, series: SeriesView<'a>) -> SessionView<'a> {
        SessionView {
            access: Access::Author,
            revision: Revision::ZERO,
            scene: Some(&self.scene),
            measure: &self.measure,
            measuring: false,
            timeline: &self.timeline,
            animations: &self.animations,
            jobs: &[],
            localizations: &self.localizations,
            io,
            batch: None,
            stitch: None,
            history: HistoryView::default(),
            series,
            plate: None,
            labels: &[],
            views: &[],
            recent: &[],
            import: &[],
            recovery: None,
            export: Export::NATIVE,
        }
    }
}

#[test]
fn every_export_tab_and_panel_builds_without_retained_key_collisions() {
    let Some(headless) = Headless::shared().ok() else {
        return;
    };
    let mut fixture = Fixture::new();
    let set = fixture
        .scene
        .objects
        .iter()
        .next()
        .expect("the fixture scene holds an object set")
        .id();
    fixture.measure.select(set, &fixture.scene);
    let surface = SurfaceSize::new(SIZE, 1.0).expect("the test surface has a positive size");
    let mut ui = Ui::<Message>::new(
        &headless.device,
        &headless.queue,
        headless.format(),
        headless.pipelines(),
    );
    let mut panes = Panes::default();
    panes.set_surface(surface);
    let mut workspace = Workspace::default();
    workspace.language = grana_i18n::Language::English;
    workspace.export_panel.open = true;
    let series = SeriesView {
        entries: &[],
        selected: 0,
    };
    let io = IoView {
        loading: None,
        document: None,
        mesh: None,
        message: None,
        failure: None,
        name: Some("test".to_string()),
        dirty: false,
        pending: 0,
        frames: 2,
        frame_interval: 1.0,
        exporting: None,
        export_message: None,
        label: None,
        store: StoreView::default(),
        network: None,
    };
    let view = fixture.view(io, series);
    let size = Vec2::new(SIZE[0] as f32, SIZE[1] as f32);
    let mut time = 0.0;
    let mut frame = |ui: &mut Ui<Message>, actions: Vec<Message>, workspace: &mut Workspace| {
        let actions = {
            let mut input = ui.update(size, 1.0, time);
            input.extend(actions);
            input
        };
        let _ = grana_editor::build(ui, actions, &view, &mut panes, workspace);
        let _ = ui.finish();
        time += 0.016;
    };
    frame(&mut ui, Vec::new(), &mut workspace);
    for tab in ExportTab::ALL {
        frame(
            &mut ui,
            vec![Message::SetExportPanel(Some(tab))],
            &mut workspace,
        );
    }
    frame(&mut ui, vec![Message::SetExportPanel(None)], &mut workspace);
    for panel in Panel::ALL {
        workspace.panel = Some(panel);
        frame(&mut ui, Vec::new(), &mut workspace);
    }
    frame(&mut ui, vec![Message::BeginFormula], &mut workspace);
    frame(
        &mut ui,
        vec![
            Message::SetFormulaName("work".to_string()),
            Message::SetFormulaKey("work_time".to_string()),
            Message::SetFormulaExpression("time_s + frame".to_string()),
        ],
        &mut workspace,
    );
    frame(&mut ui, vec![Message::ApplyFormula], &mut workspace);
}
