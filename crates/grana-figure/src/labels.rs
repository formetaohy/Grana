use std::cmp::Ordering;

use glam::{Mat4, Vec2, Vec3};
use grana_canvas::{Color, Corners, Fill, Painter, Rect};
use grana_scene::{Item, Scene, Selection};

const CHIP_HEIGHT: f32 = 15.0;
const CHIP_PAD: f32 = 5.0;
const CHIP_GAP: f32 = 3.0;
const CHIP_RISE: f32 = 10.0;
const DOT: f32 = 2.6;
const TEXT_POINTS: f32 = 10.0;
const TEXT_WIDTH: f32 = 0.60;
const CELL_HEIGHT: f32 = 20.0;
const CELL_WIDTH: f32 = 28.0;
const LIMIT: usize = 2048;
const MARGIN: f32 = 24.0;

pub struct Label {
    pub position: [f32; 3],
    pub low: [f32; 3],
    pub high: [f32; 3],
    pub text: String,
    pub color: [f32; 3],
    pub selected: bool,
}

pub struct Placed {
    at: Vec2,
    text: String,
    color: Color,
    selected: bool,
    width: f32,
}

#[derive(Clone, Copy)]
pub struct Depth {
    eye: Vec3,
    forward: Vec3,
    orthographic: bool,
}

impl Depth {
    pub fn new(camera: &grana_display::Camera) -> Self {
        Self {
            eye: camera.eye(),
            forward: camera.forward(),
            orthographic: camera.projection().orthographic(),
        }
    }

    fn of(self, point: Vec3) -> f32 {
        if self.orthographic {
            (point - self.eye).dot(self.forward)
        } else {
            point.distance(self.eye)
        }
    }
}

pub fn labels(scene: &Scene, time: u32) -> Result<Vec<Label>, grana_fault::Fault> {
    let clip = scene.clip;
    let selection_index = scene.selection_index();
    let mut labels = Vec::new();
    for set in scene.objects.iter() {
        if !scene.shown(set) || !set.labels() {
            continue;
        }
        let Some(frame) = set.frame_shared(time)? else {
            continue;
        };
        let column = scene.label_column(set)?;
        let values = scene.label_values(set)?;
        let anchors = frame.anchors();
        for (index, anchor) in anchors.into_iter().enumerate() {
            if !set.visible_object(time, index)? {
                continue;
            }
            let position = anchor.position();
            if clip.enabled() && clip.normal().dot(Vec3::from(position)) > clip.offset() {
                continue;
            }
            let bounds = anchor.bounds();
            labels.push(Label {
                position,
                low: bounds.min(),
                high: bounds.max(),
                text: text(
                    column.as_ref(),
                    values
                        .as_ref()
                        .and_then(|values| values.get(index).copied()),
                    index,
                ),
                color: set.color(),
                selected: frame.id_of(index).is_some_and(|id| {
                    selection_index.contains(&Selection {
                        set: set.id(),
                        item: Item::Object(id),
                    })
                }),
            });
        }
    }
    Ok(labels)
}

fn text(column: Option<&grana_measure::Column>, value: Option<f32>, index: usize) -> String {
    let Some(column) = column else {
        return (index + 1).to_string();
    };
    match value {
        Some(value) if value.is_finite() => crate::value(value, column.unit(), column.decimals()),
        _ => "\u{2026}".to_string(),
    }
}

#[derive(Default)]
pub struct LabelScratch {
    candidates: Vec<(bool, f32, Vec2, u32)>,
    ranges: Vec<(i32, i32, i32, i32)>,
    words: Vec<u64>,
    touched: Vec<usize>,
    grid: Vec<i32>,
    stack: Vec<usize>,
    cells: Vec<usize>,
    component: Vec<u32>,
    order: Vec<u32>,
    counts: Vec<u32>,
    starts: Vec<u32>,
    cursor: Vec<u32>,
    placed: Vec<u32>,
}

pub fn volume_labels(
    labels: &[Label],
    view_projection: Mat4,
    depth: Depth,
    rect: Rect,
    scratch: &mut LabelScratch,
) -> Vec<Placed> {
    scratch.candidates.clear();
    for (index, label) in labels.iter().enumerate() {
        let point = Vec3::from(label.position);
        let Some(at) = project(view_projection, point, rect) else {
            continue;
        };
        if !inside(rect, at) {
            continue;
        }
        scratch
            .candidates
            .push((!label.selected, depth.of(point), at, index as u32));
    }
    place(labels, scratch)
}

fn priority(candidates: &[(bool, f32, Vec2, u32)], left: u32, right: u32) -> Ordering {
    let left = &candidates[left as usize];
    let right = &candidates[right as usize];
    left.0
        .cmp(&right.0)
        .then(left.1.total_cmp(&right.1))
        .then(left.3.cmp(&right.3))
}

fn place(labels: &[Label], scratch: &mut LabelScratch) -> Vec<Placed> {
    let mut placed = Vec::new();
    scratch.ranges.clear();
    scratch.cells.clear();
    let mut bounds: Option<(i32, i32, i32, i32)> = None;
    for &(_, _, at, index) in &scratch.candidates {
        let label = &labels[index as usize];
        let width = chip_width(&label.text, label.selected);
        let chip = chip_rect(at, width, label.selected);
        let range = (
            (chip.min.x / CELL_WIDTH).floor() as i32,
            (chip.min.y / CELL_HEIGHT).floor() as i32,
            (chip.max.x / CELL_WIDTH).floor() as i32,
            (chip.max.y / CELL_HEIGHT).floor() as i32,
        );
        scratch.ranges.push(range);
        bounds = Some(match bounds {
            None => range,
            Some((x0, y0, x1, y1)) => (
                x0.min(range.0),
                y0.min(range.1),
                x1.max(range.2),
                y1.max(range.3),
            ),
        });
    }
    let Some((min_x, min_y, max_x, max_y)) = bounds else {
        return placed;
    };
    let cols = (i64::from(max_x) - i64::from(min_x) + 1) as usize;
    let rows = (i64::from(max_y) - i64::from(min_y) + 1) as usize;
    let cells = cols
        .checked_mul(rows)
        .expect("the label grid fits inside its viewport");
    if scratch.grid.len() < cells {
        scratch.grid.resize(cells, -1);
    }
    for &(first_x, first_y, last_x, last_y) in &scratch.ranges {
        for y in first_y..=last_y {
            for x in first_x..=last_x {
                let cell = (y - min_y) as usize * cols + (x - min_x) as usize;
                if scratch.grid[cell] != -2 {
                    scratch.grid[cell] = -2;
                    scratch.cells.push(cell);
                }
            }
        }
    }
    let components = flood(scratch, cols, rows);
    scratch.component.clear();
    scratch.component.resize(scratch.candidates.len(), 0);
    for (slot, &(first_x, first_y, _, _)) in scratch.ranges.iter().enumerate() {
        let cell = (first_y - min_y) as usize * cols + (first_x - min_x) as usize;
        scratch.component[slot] = scratch.grid[cell] as u32;
    }
    for &cell in &scratch.cells {
        scratch.grid[cell] = -1;
    }
    let total = scratch.component.len();
    if scratch.counts.len() < components {
        scratch.counts.resize(components, 0);
    }
    scratch.counts[..components].fill(0);
    for &component in &scratch.component {
        scratch.counts[component as usize] += 1;
    }
    if scratch.starts.len() < components {
        scratch.starts.resize(components, 0);
    }
    if scratch.cursor.len() < components {
        scratch.cursor.resize(components, 0);
    }
    let mut running = 0u32;
    for component in 0..components {
        scratch.starts[component] = running;
        scratch.cursor[component] = running;
        running += scratch.counts[component];
    }
    if scratch.order.len() < total {
        scratch.order.resize(total, 0);
    }
    for slot in 0..total {
        let component = scratch.component[slot] as usize;
        let at = scratch.cursor[component];
        scratch.order[at as usize] = slot as u32;
        scratch.cursor[component] = at + 1;
    }
    for component in 0..components {
        let low = scratch.starts[component] as usize;
        let high = low + scratch.counts[component] as usize;
        if high - low > 1 {
            scratch.order[low..high]
                .sort_unstable_by(|&left, &right| priority(&scratch.candidates, left, right));
        }
    }
    let words = cells
        .checked_add(63)
        .map(|held| held / 64)
        .expect("the label grid fits inside its viewport");
    if scratch.words.len() < words {
        scratch.words.resize(words, 0);
    }
    scratch.placed.clear();
    for &slot in &scratch.order {
        let (first_x, first_y, last_x, last_y) = scratch.ranges[slot as usize];
        let blocked = (first_y..=last_y).any(|y| {
            (first_x..=last_x).any(|x| {
                let cell = (y - min_y) as usize * cols + (x - min_x) as usize;
                scratch.words[cell / 64] & (1u64 << (cell % 64)) != 0
            })
        });
        if blocked {
            continue;
        }
        for y in first_y..=last_y {
            for x in first_x..=last_x {
                let cell = (y - min_y) as usize * cols + (x - min_x) as usize;
                let word = cell / 64;
                if scratch.words[word] == 0 {
                    scratch.touched.push(word);
                }
                scratch.words[word] |= 1u64 << (cell % 64);
            }
        }
        scratch.placed.push(slot);
    }
    for word in scratch.touched.drain(..) {
        scratch.words[word] = 0;
    }
    if scratch.placed.len() > LIMIT {
        scratch
            .placed
            .select_nth_unstable_by(LIMIT - 1, |&left, &right| {
                priority(&scratch.candidates, left, right)
            });
        scratch.placed.truncate(LIMIT);
    }
    scratch
        .placed
        .sort_unstable_by(|&left, &right| priority(&scratch.candidates, left, right));
    scratch.placed.reverse();
    for &slot in &scratch.placed {
        let candidate = &scratch.candidates[slot as usize];
        let label = &labels[candidate.3 as usize];
        placed.push(Placed {
            at: candidate.2,
            text: label.text.clone(),
            color: Color::rgb(label.color[0], label.color[1], label.color[2]),
            selected: label.selected,
            width: chip_width(&label.text, label.selected),
        });
    }
    placed
}

fn flood(scratch: &mut LabelScratch, cols: usize, rows: usize) -> usize {
    scratch.stack.clear();
    let mut components = 0usize;
    for index in 0..scratch.cells.len() {
        let cell = scratch.cells[index];
        if scratch.grid[cell] != -2 {
            continue;
        }
        let id = i32::try_from(components).expect("the label grid components fit inside i32");
        scratch.grid[cell] = id;
        scratch.stack.push(cell);
        while let Some(at) = scratch.stack.pop() {
            let x = at % cols;
            let y = at / cols;
            let neighbours = [
                (x > 0).then_some(at - 1),
                (x + 1 < cols).then_some(at + 1),
                (y > 0).then_some(at - cols),
                (y + 1 < rows).then_some(at + cols),
            ];
            for neighbour in neighbours.into_iter().flatten() {
                if scratch.grid[neighbour] == -2 {
                    scratch.grid[neighbour] = id;
                    scratch.stack.push(neighbour);
                }
            }
        }
        components += 1;
    }
    components
}

fn project(view_projection: Mat4, point: Vec3, rect: Rect) -> Option<Vec2> {
    let clip = view_projection * point.extend(1.0);
    if clip.w <= 1.0e-6 {
        return None;
    }
    let ndc = clip.truncate() / clip.w;
    if ndc.x < -1.0 || ndc.x > 1.0 || ndc.y < -1.0 || ndc.y > 1.0 {
        return None;
    }
    Some(Vec2::new(
        rect.min.x + (ndc.x * 0.5 + 0.5) * rect.width(),
        rect.min.y + (0.5 - ndc.y * 0.5) * rect.height(),
    ))
}

fn inside(rect: Rect, at: Vec2) -> bool {
    at.x >= rect.min.x + MARGIN
        && at.x <= rect.max.x - MARGIN
        && at.y >= rect.min.y + MARGIN
        && at.y <= rect.max.y - MARGIN
}

fn chip_width(text: &str, selected: bool) -> f32 {
    let glyphs = text.chars().count() as f32 * TEXT_POINTS * TEXT_WIDTH;
    glyphs + 2.0 * CHIP_PAD + DOT + CHIP_GAP + if selected { 2.0 } else { 0.0 }
}

fn chip_rect(at: Vec2, width: f32, selected: bool) -> Rect {
    let height = CHIP_HEIGHT + if selected { 2.0 } else { 0.0 };
    let bottom = at.y - CHIP_RISE;
    Rect::from_min_size(
        Vec2::new(at.x - 0.5 * width, bottom - height),
        Vec2::new(width, height),
    )
}

pub(crate) fn paint(painter: &mut Painter, pane: Rect, placed: &[Placed]) {
    if placed.is_empty() {
        return;
    }
    let previous = painter.clip();
    painter.push_clip(pane, Corners::ZERO);
    for label in placed {
        let rect = chip_rect(label.at, label.width, label.selected);
        draw(painter, label, rect);
    }
    painter.pop_clip(previous);
}

fn draw(painter: &mut Painter, label: &Placed, rect: Rect) {
    let background = if label.selected {
        Color::black_alpha(0.74)
    } else {
        Color::black_alpha(0.56)
    };
    let border = if label.selected {
        Color::rgba(1.0, 0.86, 0.45, 0.55)
    } else {
        Color::white_alpha(0.14)
    };
    painter.outlined(
        rect,
        Corners::all(3.0),
        Fill::Solid(background),
        grana_canvas::Border {
            width: 0.75,
            color: border,
        },
    );
    let accent = if label.selected {
        Color::rgba(1.0, 0.86, 0.45, 1.0)
    } else {
        label.color
    };
    painter.rect(
        Rect::from_center_size(
            Vec2::new(rect.min.x + CHIP_PAD + 0.5 * DOT, rect.center().y),
            Vec2::splat(DOT),
        ),
        Corners::all(0.5 * DOT),
        accent,
    );
    let top = rect.min.y + 0.5 * (rect.height() - TEXT_POINTS * 1.32);
    painter.text_at(
        Vec2::new(rect.min.x + CHIP_PAD + DOT + CHIP_GAP, top),
        &label.text,
        grana_canvas::TextStyle::new(
            grana_canvas::TypeStyle::new(TEXT_POINTS, 600.0, TEXT_POINTS * 1.32),
            Color::rgba(1.0, 1.0, 1.0, 0.94),
        ),
    );
    painter.segment(
        Vec2::new(label.at.x, rect.max.y),
        label.at,
        1.0,
        Color::white_alpha(0.28),
    );
    painter.rect(
        Rect::from_center_size(label.at, Vec2::splat(DOT)),
        Corners::all(0.5 * DOT),
        accent,
    );
}
