use glam::Vec2;
use grana_ui::Rect;

use crate::navigation::Navigation;

pub(crate) const MARGIN: f32 = 10.0;
pub(crate) const TOOLBAR_HEIGHT: f32 = 46.0;
pub(crate) const SIDEBAR_WIDTH: f32 = 340.0;
pub(crate) const SIDEBAR_PAD: f32 = 14.0;
const RAIL: f32 = 80.0;
const GAP: f32 = 10.0;
const TIMELINE: f32 = 52.0;
const MIN_STAGE: f32 = 204.0;
const TOP: f32 = MARGIN + TOOLBAR_HEIGHT + GAP;

pub(super) struct Layout {
    pub rail: Rect,
    pub project: Rect,
    pub tools: Rect,
    pub actions: Rect,
    pub inspector: Option<Rect>,
    pub safe: Rect,
    pub transport: Option<Rect>,
    pub dock: Option<Rect>,
}

impl Layout {
    pub(super) fn height(requested: f32, size: Vec2, timed: bool) -> f32 {
        let reserved = TOP + MIN_STAGE + GAP + MARGIN + if timed { TIMELINE + GAP } else { 0.0 };
        requested.clamp(210.0, (size.y - reserved).max(210.0))
    }

    pub(super) fn new(nav: Navigation, size: Vec2, timed: bool, controls: bool) -> Self {
        let right = size.x - MARGIN;
        let bottom = size.y - MARGIN;
        let band = |left, width| {
            Rect::from_min_size(Vec2::new(left, MARGIN), Vec2::new(width, TOOLBAR_HEIGHT))
        };
        let work =
            |left, top, end, floor| Rect::from_min_max(Vec2::new(left, top), Vec2::new(end, floor));
        let rail = work(0.0, TOP, RAIL, bottom);
        let end = right
            - if controls {
                crate::chrome::CONTROLS_WIDTH + GAP
            } else {
                0.0
            };
        let actions = band(end - 214.0, 214.0);
        let tools = band((size.x * 0.5 - 142.0).min(actions.min.x - 294.0), 284.0);
        let project = band(
            MARGIN,
            (tools.min.x - GAP - MARGIN).min(RAIL + SIDEBAR_WIDTH - MARGIN),
        );
        let dock = nav.panel().map(|_| {
            let height = Self::height(nav.height, size, timed);
            work(RAIL, bottom - height, right, bottom)
        });
        let floor = dock.map_or(bottom, |rect| rect.min.y - GAP);
        let inspector = nav
            .inspector
            .map(|_| work(RAIL, TOP, RAIL + SIDEBAR_WIDTH, floor));
        let left = inspector.map_or(RAIL, |rect| rect.max.x + GAP);
        let transport = timed.then(|| work(left, floor - TIMELINE, right, floor));
        let safe = work(
            left,
            TOP,
            right,
            transport.map_or(floor, |rect| rect.min.y - GAP),
        );
        Self {
            rail,
            project,
            tools,
            actions,
            inspector,
            safe,
            transport,
            dock,
        }
    }
}
