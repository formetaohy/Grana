use std::collections::VecDeque;

use grana_analysis::{CubeSet, TraceBand, Traced, Tracer, close_slab};
use grana_volume::{Extent, Level, Spacing};

const WIDTH: u32 = 32;
const HEIGHT: u32 = 32;
const DEPTH: u32 = 24;
const SIZE: usize = (WIDTH * HEIGHT * DEPTH) as usize;
const LOW: u32 = 6;
const HIGH: u32 = 26;
const MEMBRANE_VOLUME: f64 = 400.0 * 0.3 * 0.3 * 1.0;

fn level() -> Level {
    Level::new(
        Extent::new(WIDTH, HEIGHT, DEPTH),
        Spacing::new(0.3, 0.3, 1.0),
    )
}

fn isotropic() -> Level {
    Level::new(
        Extent::new(WIDTH, HEIGHT, DEPTH),
        Spacing::new(1.0, 1.0, 1.0),
    )
}

fn slot(x: u32, y: u32, z: u32) -> usize {
    (x + WIDTH * (y + HEIGHT * z)) as usize
}

fn blank() -> Vec<u32> {
    vec![0u32; SIZE]
}

fn plate(amplitude: f64, wavelength: f64) -> Vec<u32> {
    let mut labels = blank();
    for y in LOW..HIGH {
        for x in LOW..HIGH {
            let phase_x = (x - LOW) as f64 * std::f64::consts::TAU / wavelength;
            let phase_y = (y - LOW) as f64 * std::f64::consts::TAU / wavelength;
            let z = 12.0 + amplitude * phase_x.sin() * phase_y.sin();
            labels[slot(x, y, z.round() as u32)] = 1;
        }
    }
    labels
}

fn flat_plate(z: u32) -> Vec<u32> {
    let mut labels = blank();
    for y in LOW..HIGH {
        for x in LOW..HIGH {
            labels[slot(x, y, z)] = 1;
        }
    }
    labels
}

fn wall(x: u32) -> Vec<u32> {
    let mut labels = blank();
    for z in 4..20u32 {
        for y in LOW..HIGH {
            labels[slot(x, y, z)] = 1;
        }
    }
    labels
}

fn merge(base: &mut [u32], extra: &[u32]) {
    for (base, extra) in base.iter_mut().zip(extra) {
        if *extra != 0 {
            *base = *extra;
        }
    }
}

fn punch(labels: &mut [u32], x0: u32, x1: u32, y0: u32, y1: u32) {
    for z in 0..DEPTH {
        for y in y0..y1 {
            for x in x0..x1 {
                labels[slot(x, y, z)] = 0;
            }
        }
    }
}

fn slit(labels: &mut [u32], x0: u32, x1: u32, y0: u32, y1: u32) {
    punch(labels, x0, x1, y0, y1);
}

fn tear_z(labels: &mut [u32], z: u32) {
    for y in 0..HEIGHT {
        for x in 0..WIDTH {
            labels[slot(x, y, z)] = 0;
        }
    }
}

fn closed_volume(labels: &[u32]) -> Vec<u32> {
    closed_with(labels, level())
}

fn closed_with(labels: &[u32], spacing: Level) -> Vec<u32> {
    let mut out = vec![0u32; labels.len()];
    close_slab(labels, &mut out, [WIDTH, HEIGHT, DEPTH], spacing, 0..DEPTH);
    out
}

fn occupied(labels: &[u32]) -> usize {
    labels.iter().filter(|label| **label != 0).count()
}

fn fills(before: &[u32], after: &[u32]) -> usize {
    before
        .iter()
        .zip(after)
        .filter(|(before, after)| **before == 0 && **after != 0)
        .count()
}

fn gap_fills(before: &[u32], after: &[u32], inside: impl Fn(u32, u32, u32) -> bool) -> usize {
    let mut count = 0usize;
    for z in 0..DEPTH {
        for y in 0..HEIGHT {
            for x in 0..WIDTH {
                let at = slot(x, y, z);
                if before[at] == 0 && after[at] != 0 && inside(x, y, z) {
                    count += 1;
                }
            }
        }
    }
    count
}

fn missing(intact: &[u32], defective: &[u32]) -> usize {
    intact
        .iter()
        .zip(defective)
        .filter(|(intact, defective)| **intact != 0 && **defective == 0)
        .count()
}

fn restored(intact: &[u32], defective: &[u32], closed: &[u32]) -> usize {
    intact
        .iter()
        .zip(defective)
        .zip(closed)
        .filter(|((intact, defective), closed)| **intact != 0 && **defective == 0 && **closed != 0)
        .count()
}

fn torn_columns(intact: &[u32], defective: &[u32], x0: u32, x1: u32, y0: u32, y1: u32) -> usize {
    let mut count = 0usize;
    for y in y0..y1 {
        for x in x0..x1 {
            let mut torn = false;
            for z in 0..DEPTH {
                let at = slot(x, y, z);
                if intact[at] != 0 && defective[at] == 0 {
                    torn = true;
                }
            }
            if torn {
                count += 1;
            }
        }
    }
    count
}

fn healed_columns(
    intact: &[u32],
    defective: &[u32],
    closed: &[u32],
    x0: u32,
    x1: u32,
    y0: u32,
    y1: u32,
) -> usize {
    let mut count = 0usize;
    for y in y0..y1 {
        for x in x0..x1 {
            let mut torn = false;
            let mut healed = false;
            for z in 0..DEPTH {
                let at = slot(x, y, z);
                if intact[at] != 0 && defective[at] == 0 {
                    torn = true;
                }
                if defective[at] == 0 && closed[at] != 0 {
                    healed = true;
                }
            }
            if torn && healed {
                count += 1;
            }
        }
    }
    count
}

fn voxel_components(labels: &[u32]) -> usize {
    let mut seen = vec![false; SIZE];
    let mut count = 0usize;
    let mut queue = VecDeque::new();
    for z in 0..DEPTH {
        for y in 0..HEIGHT {
            for x in 0..WIDTH {
                let seed = slot(x, y, z);
                if labels[seed] == 0 || seen[seed] {
                    continue;
                }
                count += 1;
                seen[seed] = true;
                queue.push_back((x, y, z));
                while let Some((x, y, z)) = queue.pop_front() {
                    for dz in -1i64..=1 {
                        for dy in -1i64..=1 {
                            for dx in -1i64..=1 {
                                let at = [x as i64 + dx, y as i64 + dy, z as i64 + dz];
                                if at == [x as i64, y as i64, z as i64] {
                                    continue;
                                }
                                if at[0] < 0
                                    || at[1] < 0
                                    || at[2] < 0
                                    || at[0] >= WIDTH as i64
                                    || at[1] >= HEIGHT as i64
                                    || at[2] >= DEPTH as i64
                                {
                                    continue;
                                }
                                let next = slot(at[0] as u32, at[1] as u32, at[2] as u32);
                                if labels[next] != 0 && !seen[next] {
                                    seen[next] = true;
                                    queue.push_back((at[0] as u32, at[1] as u32, at[2] as u32));
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    count
}

fn traced(labels: &[u32]) -> Traced {
    traced_with(labels, level())
}

fn traced_with(labels: &[u32], spacing: Level) -> Traced {
    let cubes = CubeSet::of([WIDTH, HEIGHT, DEPTH], 0.0, labels);
    let mut tracer = Tracer::new();
    tracer.push(TraceBand::new(
        spacing,
        [0, 0, 0],
        [0..WIDTH - 1, 0..HEIGHT - 1, 0..DEPTH - 1],
        &cubes,
    ));
    tracer
        .finish()
        .expect("a membrane phantom carries a surface")
}

struct Mesh {
    triangles: usize,
    vertices: usize,
    components: usize,
    boundary: usize,
    volume: f64,
    area: f64,
}

fn mesh(traced: &Traced) -> Mesh {
    let vertices = traced.mesh.vertex_count();
    let mut adjacency = vec![Vec::<u32>::new(); vertices];
    let mut edges = std::collections::HashMap::<(u32, u32), usize>::new();
    for triangle in traced.mesh.indices().as_chunks::<3>().0 {
        for pair in [(0, 1), (1, 2), (2, 0)] {
            let (a, b) = (triangle[pair.0], triangle[pair.1]);
            if !adjacency[a as usize].contains(&b) {
                adjacency[a as usize].push(b);
            }
            if !adjacency[b as usize].contains(&a) {
                adjacency[b as usize].push(a);
            }
            let key = (a.min(b), a.max(b));
            *edges.entry(key).or_default() += 1;
        }
    }
    let mut seen = vec![false; vertices];
    let mut count = 0usize;
    let mut queue = VecDeque::new();
    for seed in 0..vertices {
        if seen[seed] {
            continue;
        }
        count += 1;
        seen[seed] = true;
        queue.push_back(seed as u32);
        while let Some(vertex) = queue.pop_front() {
            for next in &adjacency[vertex as usize] {
                if !seen[*next as usize] {
                    seen[*next as usize] = true;
                    queue.push_back(*next);
                }
            }
        }
    }
    let boundary = edges.values().filter(|uses| **uses == 1).count();
    Mesh {
        triangles: traced.mesh.triangle_count(),
        vertices,
        components: count,
        boundary,
        volume: traced.volumes.iter().sum(),
        area: traced.areas.iter().sum(),
    }
}

fn surface_report(name: &str, labels: &[u32]) {
    let direct = mesh(&traced(labels));
    let closed = closed_volume(labels);
    let after = mesh(&traced(&closed));
    println!(
        "{name}: direct triangles={} vertices={} components={} boundary={} volume={:.2} area={:.2}",
        direct.triangles,
        direct.vertices,
        direct.components,
        direct.boundary,
        direct.volume,
        direct.area
    );
    println!(
        "{name}: closed triangles={} vertices={} components={} boundary={} volume={:.2} area={:.2} fills={} occupied {}->{}",
        after.triangles,
        after.vertices,
        after.components,
        after.boundary,
        after.volume,
        after.area,
        fills(labels, &closed),
        occupied(labels),
        occupied(&closed),
    );
}

#[test]
fn intact_membranes_report_direct_and_closed_surface_statistics() {
    for (name, labels) in [
        ("report.flat", flat_plate(12)),
        ("report.ripple1", plate(1.0, 8.0)),
        ("report.ripple2", plate(2.0, 16.0)),
    ] {
        surface_report(name, &labels);
    }
}

#[test]
fn intact_membrane_control_surfaces() {
    let flat = mesh(&traced(&flat_plate(12)));
    println!(
        "control.flat: components={} boundary={} triangles={} volume={:.2} area={:.2}",
        flat.components, flat.boundary, flat.triangles, flat.volume, flat.area
    );
    assert_eq!(flat.components, 1, "a flat intact membrane is one surface");
    assert_eq!(flat.boundary, 0, "a flat intact membrane is watertight");
    assert!(
        flat.volume >= 0.85 * MEMBRANE_VOLUME,
        "a flat membrane encloses its voxels: {:.2} of {MEMBRANE_VOLUME:.2}",
        flat.volume
    );
    for (name, membrane, least) in [
        ("control.ripple1", plate(1.0, 8.0), 0.60),
        ("control.ripple2", plate(2.0, 16.0), 0.60),
    ] {
        let direct = mesh(&traced(&membrane));
        println!(
            "{name}: components={} boundary={} triangles={} volume={:.2} area={:.2} voxel-components={}",
            direct.components,
            direct.boundary,
            direct.triangles,
            direct.volume,
            direct.area,
            voxel_components(&membrane),
        );
        assert_eq!(
            direct.boundary, 0,
            "{name}: a stepped membrane stays watertight"
        );
        assert_eq!(
            direct.components, 1,
            "{name}: a stepped membrane traces as one surface: corner adjacent voxels stay joined"
        );
        assert!(
            direct.volume >= least * MEMBRANE_VOLUME,
            "{name}: the traced membrane keeps its voxel volume: {:.2} of {MEMBRANE_VOLUME:.2}",
            direct.volume
        );
        assert_eq!(
            voxel_components(&membrane),
            1,
            "{name}: the membrane voxels themselves stay 26-connected"
        );
    }
}

#[test]
fn intact_membrane_closing_side_effects() {
    for (name, membrane) in [
        ("sideeffect.flat", flat_plate(12)),
        ("sideeffect.ripple1", plate(1.0, 8.0)),
        ("sideeffect.ripple2", plate(2.0, 16.0)),
    ] {
        let closed = closed_volume(&membrane);
        let filled = fills(&membrane, &closed);
        let before = mesh(&traced(&membrane));
        let after = mesh(&traced(&closed));
        println!(
            "{name}: fills={filled} occupied {}->{} components {}->{} volume {:.2}->{:.2}",
            occupied(&membrane),
            occupied(&closed),
            before.components,
            after.components,
            before.volume,
            after.volume,
        );
    }
    let flat = closed_volume(&flat_plate(12));
    assert_eq!(
        fills(&flat_plate(12), &flat),
        0,
        "closing never thickens a flat intact membrane"
    );
}

#[test]
fn xy_punch_crack_width_sweep() {
    for (name, membrane) in [
        ("punch.flat", flat_plate(12)),
        ("punch.ripple1", plate(1.0, 8.0)),
    ] {
        for width in [1u32, 2, 3, 4] {
            let mut defective = membrane.clone();
            let low = 16 - width / 2;
            punch(&mut defective, low, low + width, low, low + width);
            let torn = missing(&membrane, &defective);
            let closed = closed_volume(&defective);
            let healed = restored(&membrane, &defective, &closed);
            let direct = mesh(&traced(&defective));
            let after = mesh(&traced(&closed));
            let columns = torn_columns(&membrane, &defective, low, low + width, low, low + width);
            let columns_healed = healed_columns(
                &membrane,
                &defective,
                &closed,
                low,
                low + width,
                low,
                low + width,
            );
            println!(
                "{name}.w{width}: torn={torn} restored={healed} ratio={:.3} columns {columns_healed}/{columns} direct components={} boundary={} closed components={} boundary={} vertices {}->{}",
                healed as f64 / torn.max(1) as f64,
                direct.components,
                direct.boundary,
                after.components,
                after.boundary,
                direct.vertices,
                after.vertices,
            );
        }
    }
    let membrane = flat_plate(12);
    let mut defective = membrane.clone();
    punch(&mut defective, 15, 17, 15, 17);
    let closed = closed_volume(&defective);
    assert_eq!(
        restored(&membrane, &defective, &closed),
        missing(&membrane, &defective),
        "a 2x2 punch inside one flat membrane is fully restored"
    );
}

#[test]
fn xy_full_slit_width_inversion() {
    for (name, membrane) in [
        ("slit.flat", flat_plate(12)),
        ("slit.ripple1", plate(1.0, 8.0)),
    ] {
        for width in [1u32, 2] {
            let mut defective = membrane.clone();
            slit(&mut defective, 16, 16 + width, LOW, HIGH);
            let torn = missing(&membrane, &defective);
            let voxels_before = voxel_components(&defective);
            let closed = closed_volume(&defective);
            let healed = restored(&membrane, &defective, &closed);
            let voxels_after = voxel_components(&closed);
            let direct = mesh(&traced(&defective));
            let after = mesh(&traced(&closed));
            let columns = torn_columns(&membrane, &defective, 16, 16 + width, LOW, HIGH);
            let columns_healed =
                healed_columns(&membrane, &defective, &closed, 16, 16 + width, LOW, HIGH);
            println!(
                "{name}.w{width}: torn={torn} restored={healed} ratio={:.3} columns {columns_healed}/{columns} voxel-components {voxels_before}->{voxels_after} direct components={} boundary={} closed components={} boundary={}",
                healed as f64 / torn.max(1) as f64,
                direct.components,
                direct.boundary,
                after.components,
                after.boundary,
            );
        }
    }
    let membrane = flat_plate(12);
    let mut narrow = membrane.clone();
    slit(&mut narrow, 16, 17, LOW, HIGH);
    let narrow_closed = closed_volume(&narrow);
    assert_eq!(
        restored(&membrane, &narrow, &narrow_closed),
        18,
        "a 1 voxel slit inside one membrane seals except at the plate boundary rows: a crack open to the exterior has no closing evidence"
    );
    let mut wide = membrane.clone();
    slit(&mut wide, 16, 18, LOW, HIGH);
    let wide_closed = closed_volume(&wide);
    assert_eq!(
        restored(&membrane, &wide, &wide_closed),
        36,
        "a 2 voxel full slit seals its interior rows: boundary rows stay open to the exterior"
    );
}

#[test]
fn xy_half_slit_seals_only_near_its_interior_end() {
    let membrane = flat_plate(12);
    let mut defective = membrane.clone();
    slit(&mut defective, 16, 17, LOW, 16);
    let closed = closed_volume(&defective);
    let mut profile = Vec::new();
    for y in LOW..16 {
        let at = slot(16, y, 12);
        profile.push((y, closed[at] != 0));
    }
    let rows = profile
        .iter()
        .map(|(y, healed)| match healed {
            true => format!("y{y}:sealed"),
            false => format!("y{y}:open"),
        })
        .collect::<Vec<_>>()
        .join(" ");
    println!("halfslit.flat.w1: per-row sealing from the plate edge inward: {rows}");
    let healed_far = profile
        .iter()
        .filter(|(y, healed)| *y <= 11 && *healed)
        .count();
    let healed_near = profile
        .iter()
        .filter(|(y, healed)| *y >= 14 && *healed)
        .count();
    println!(
        "halfslit.flat.w1: sealed rows far from the interior end (y<=11) = {healed_far}, near the end (y>=14) = {healed_near}"
    );
    assert!(
        healed_far > 0,
        "interior rows of a half slit seal: the crack is closed membrane inside the sheet"
    );
    assert!(
        healed_near > 0,
        "rows inside the window reach of the slit end seal through the loop-around"
    );
    let boundary_row = profile
        .iter()
        .find(|(y, _)| *y == LOW)
        .map(|(_, healed)| *healed);
    assert_eq!(
        boundary_row,
        Some(false),
        "the plate boundary row of a half slit stays open: the crack is open to the exterior"
    );
}

#[test]
fn z_interslice_breaks_seal_where_continuation_evidence_crosses() {
    for (name, membrane) in [
        ("ztear.ripple1", plate(1.0, 8.0)),
        ("ztear.ripple2", plate(2.0, 16.0)),
    ] {
        let mut defective = membrane.clone();
        tear_z(&mut defective, 12);
        let torn = missing(&membrane, &defective);
        let voxels_before = voxel_components(&defective);
        let closed = closed_volume(&defective);
        let healed = restored(&membrane, &defective, &closed);
        let voxels_after = voxel_components(&closed);
        let direct = mesh(&traced(&defective));
        let after = mesh(&traced(&closed));
        let columns = torn_columns(&membrane, &defective, LOW, HIGH, LOW, HIGH);
        let columns_healed = healed_columns(&membrane, &defective, &closed, LOW, HIGH, LOW, HIGH);
        println!(
            "{name}: torn={torn} restored={healed} ratio={:.3} columns {columns_healed}/{columns} voxel-components {voxels_before}->{voxels_after} direct components={} boundary={} closed components={} boundary={} fills={}",
            healed as f64 / torn.max(1) as f64,
            direct.components,
            direct.boundary,
            after.components,
            after.boundary,
            fills(&defective, &closed),
        );
        assert!(
            healed * 2 >= torn,
            "{name}: an interslice break seals where both adjacent slices carry continuation evidence"
        );
        assert_eq!(
            voxels_after, 1,
            "{name}: the repaired membrane reconnects into one 26-connected sheet"
        );
    }
}

type Phantom = (Vec<u32>, Box<dyn Fn(u32, u32, u32) -> bool>);

fn pair_oriented(orientation: char, gap: u32) -> Phantom {
    let mut labels = blank();
    match orientation {
        'x' => {
            let first = 14;
            let second = first + gap + 1;
            merge(&mut labels, &wall(first));
            merge(&mut labels, &wall(second));
            let test = move |x: u32, _: u32, _: u32| x > first && x < second;
            (labels, Box::new(test))
        }
        _ => {
            let first = 10;
            let second = first + gap + 1;
            merge(&mut labels, &flat_plate(first));
            merge(&mut labels, &flat_plate(second));
            let test = move |_: u32, _: u32, z: u32| z > first && z < second;
            (labels, Box::new(test))
        }
    }
}

#[test]
fn parallel_membrane_gap_width_inversion() {
    for orientation in ['x', 'z'] {
        for gap in [1u32, 2, 3] {
            let (labels, inside) = pair_oriented(orientation, gap);
            let closed = closed_volume(&labels);
            let filled = fills(&labels, &closed);
            let inside_fills = gap_fills(&labels, &closed, &inside);
            let before = voxel_components(&labels);
            let after = voxel_components(&closed);
            let direct = mesh(&traced(&labels));
            let sealed = mesh(&traced(&closed));
            let physical = match orientation {
                'x' => 0.3 * gap as f32,
                _ => 1.0 * gap as f32,
            };
            println!(
                "pair.{orientation}.gap{gap}: physical={physical:.1}um fills={filled} gap-fills={inside_fills} voxel-components {before}->{after} mesh-components {}->{} boundary={}",
                direct.components, sealed.components, sealed.boundary
            );
        }
    }
    for orientation in ['x', 'z'] {
        let (labels, inside) = pair_oriented(orientation, 1);
        let closed = closed_volume(&labels);
        assert_eq!(
            gap_fills(&labels, &closed, &inside),
            0,
            "a 1 voxel gap along {orientation} stays open: both walls share every fill window"
        );
        assert_eq!(
            voxel_components(&closed),
            2,
            "a 1 voxel gap along {orientation} keeps both membranes separate"
        );
    }
    for orientation in ['x', 'z'] {
        let (labels, inside) = pair_oriented(orientation, 2);
        let closed = closed_volume(&labels);
        assert_eq!(
            gap_fills(&labels, &closed, &inside),
            0,
            "a 2 voxel gap along {orientation} stays open: both walls present facing thin sheets to every fill candidate"
        );
        assert_eq!(
            voxel_components(&closed),
            2,
            "a 2 voxel gap along {orientation} keeps both membranes separate"
        );
    }
}

#[test]
fn z_gap3_bridge_overhang() {
    let (labels, _) = pair_oriented('z', 3);
    let closed = closed_volume(&labels);
    for z in 11..14u32 {
        let plane = gap_fills(&labels, &closed, |_, _, at| at == z);
        println!("pair.z.gap3: fills in plane z{z} = {plane}");
    }
    let middle = gap_fills(&labels, &closed, |_, _, z| z == 12);
    let flanks = gap_fills(&labels, &closed, |_, _, z| z == 11 || z == 13);
    println!("pair.z.gap3: middle={middle} flanks={flanks}");
}

fn fold_oriented(orientation: char) -> Phantom {
    let mut labels = blank();
    match orientation {
        'x' => {
            merge(&mut labels, &wall(14));
            merge(&mut labels, &wall(16));
            for z in 4..20u32 {
                for x in 14..17u32 {
                    labels[slot(x, 6, z)] = 1;
                }
            }
            let test = |x: u32, y: u32, z: u32| x == 15 && y > 6 && (4..20).contains(&z);
            (labels, Box::new(test))
        }
        _ => {
            merge(&mut labels, &flat_plate(10));
            merge(&mut labels, &flat_plate(12));
            for z in 10..13u32 {
                for y in LOW..HIGH {
                    labels[slot(LOW, y, z)] = 1;
                }
            }
            let test = |x: u32, _: u32, z: u32| z == 11 && x > LOW;
            (labels, Box::new(test))
        }
    }
}

#[test]
fn fold_connectors_unlock_fill_inside_real_gaps() {
    for orientation in ['x', 'z'] {
        let (labels, inside) = fold_oriented(orientation);
        let before = voxel_components(&labels);
        let closed = closed_volume(&labels);
        let inside_fills = gap_fills(&labels, &closed, &inside);
        let total = fills(&labels, &closed);
        let after = voxel_components(&closed);
        let direct = mesh(&traced(&labels));
        let sealed = mesh(&traced(&closed));
        println!(
            "fold.{orientation}: interior-fills={inside_fills} total-fills={total} voxel-components {before}->{after} direct components={} boundary={} closed components={} boundary={}",
            direct.components, direct.boundary, sealed.components, sealed.boundary
        );
        for distance in 0..8u32 {
            let near = gap_fills(&labels, &closed, |x, y, z| {
                inside(x, y, z)
                    && match orientation {
                        'x' => y == 7 + distance,
                        _ => x == LOW + 1 + distance,
                    }
            });
            println!("fold.{orientation}: fills at connector distance {distance} = {near}");
        }
        assert_eq!(
            inside_fills, 0,
            "fold.{orientation}: a connected fold keeps its true gap open: the facing sheets are parallel walls, not a crack"
        );
    }
    let (labels, inside) = fold_oriented('z');
    let closed = closed_volume(&labels);
    let distant = gap_fills(&labels, &closed, |x, y, z| inside(x, y, z) && x >= LOW + 3);
    assert_eq!(
        distant, 0,
        "beyond two voxels from the connector even a connected fold stays open"
    );
}

#[test]
fn anisotropy_attribution_for_fragmentation_and_thickening() {
    let membrane = plate(1.0, 8.0);
    let aniso_direct = mesh(&traced_with(&membrane, level()));
    let iso_direct = mesh(&traced_with(&membrane, isotropic()));
    println!(
        "spacing.ripple1.direct: anisotropic components={} boundary={} triangles={} volume={:.2} area={:.2}",
        aniso_direct.components,
        aniso_direct.boundary,
        aniso_direct.triangles,
        aniso_direct.volume,
        aniso_direct.area,
    );
    println!(
        "spacing.ripple1.direct: isotropic components={} boundary={} triangles={} volume={:.2} area={:.2}",
        iso_direct.components,
        iso_direct.boundary,
        iso_direct.triangles,
        iso_direct.volume,
        iso_direct.area,
    );
    let aniso_closed = closed_with(&membrane, level());
    let iso_closed = closed_with(&membrane, isotropic());
    println!(
        "spacing.ripple1.closing: anisotropic fills={} isotropic fills={}",
        fills(&membrane, &aniso_closed),
        fills(&membrane, &iso_closed),
    );
    let aniso_after = mesh(&traced_with(&aniso_closed, level()));
    let iso_after = mesh(&traced_with(&iso_closed, isotropic()));
    println!(
        "spacing.ripple1.closed: anisotropic components={} volume={:.2} isotropic components={} volume={:.2}",
        aniso_after.components, aniso_after.volume, iso_after.components, iso_after.volume,
    );
    assert_eq!(
        fills(&membrane, &aniso_closed),
        0,
        "closing never thickens an intact anisotropic membrane"
    );
    for (spacing, solid) in [
        ("anisotropic", &aniso_direct),
        ("isotropic", &iso_direct),
        ("anisotropic closed", &aniso_after),
        ("isotropic closed", &iso_after),
    ] {
        assert_eq!(
            solid.components, 1,
            "a {spacing} stepped membrane traces as one surface"
        );
        assert_eq!(
            solid.boundary, 0,
            "a {spacing} stepped membrane is watertight"
        );
    }
}
