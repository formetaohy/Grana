use glam::Vec3;
use grana_geometry::{Ball, Bounds, Union};
use grana_i18n::Fault;
use grana_object::{
    FilamentEdit, FilamentSet, FilamentStatistics, FilamentTopology, ObjectAnchor, Skeleton,
};
use grana_volume::Spacing;

pub fn apply(set: &FilamentSet, edit: &FilamentEdit, voxel: Spacing) -> Result<FilamentSet, Fault> {
    let anchors = set
        .objects()
        .iter()
        .map(|statistics| ObjectAnchor::new(statistics.centroid(), statistics.bounds()))
        .collect::<Vec<_>>();
    let resolved = grana_object::assign(&[edit.object()], &anchors, voxel);
    let Some(Some(index)) = resolved.first().copied() else {
        return Err(Fault::FilamentEditMissing {
            time: edit.frame(),
            filaments: set.object_count(),
        });
    };
    let skeleton = edit.apply_skeleton(&set.skeletons()[index])?;
    let measures = skeleton.measures();
    if !(measures.length() > 0.0 && measures.diameter() > 0.0) {
        return Err(Fault::FilamentEditEmpty {
            verb: edit.kind().verb().to_string(),
            frame: edit.frame(),
        });
    }
    let balls = balls(&skeleton);
    let union = Union::new(balls).ok_or(Fault::FilamentTooDense { object: index })?;
    let volume = union.volume();
    if !(volume.is_finite() && volume > 0.0) {
        return Err(Fault::FilamentEditEmpty {
            verb: edit.kind().verb().to_string(),
            frame: edit.frame(),
        });
    }
    let topology = topology(&skeleton);
    let mut low = [f32::INFINITY; 3];
    let mut high = [f32::NEG_INFINITY; 3];
    let mut sum = [0.0f64; 3];
    for node in skeleton.nodes() {
        for axis in 0..3 {
            low[axis] = low[axis].min(node[axis]);
            high[axis] = high[axis].max(node[axis]);
            sum[axis] += f64::from(node[axis]);
        }
    }
    let count = skeleton.nodes().len() as f64;
    let centroid = [0, 1, 2].map(|axis| (sum[axis] / count) as f32);
    let statistics = FilamentStatistics::new(
        measures.length(),
        measures.diameter(),
        volume,
        topology,
        centroid,
        Bounds::new(low, high),
    );
    let (vertices, indices) = union.mesh(0);
    set.replace_object(index, skeleton, statistics, vertices, indices)
        .map_err(|error| Fault::external(error.to_string()))
}

fn topology(skeleton: &Skeleton) -> FilamentTopology {
    let count = skeleton.nodes().len();
    let mut degrees = vec![0u32; count];
    for edge in skeleton.edges() {
        degrees[edge[0] as usize] += 1;
        degrees[edge[1] as usize] += 1;
    }
    let terminals = degrees.iter().filter(|degree| **degree == 1).count() as u32;
    let junctions = degrees.iter().filter(|degree| **degree >= 3).count() as u32;
    let branches = 1 + degrees
        .iter()
        .filter(|degree| **degree >= 3)
        .map(|degree| degree - 2)
        .sum::<u32>();
    FilamentTopology::new(branches, terminals, junctions, count as u32)
}

fn balls(skeleton: &Skeleton) -> Vec<Ball> {
    let nodes = skeleton.nodes();
    let mut balls = Vec::new();
    for edge in skeleton.edges() {
        let first = nodes[edge[0] as usize];
        let second = nodes[edge[1] as usize];
        let start = Vec3::new(first[0], first[1], first[2]);
        let end = Vec3::new(second[0], second[1], second[2]);
        let distance = start.distance(end);
        let step = first[3].min(second[3]).max(1.0e-6);
        let count = (distance / step).ceil().max(1.0) as usize;
        balls.push(Ball::new([first[0], first[1], first[2]], first[3]));
        for index in 1..count {
            let fraction = index as f32 / count as f32;
            let center = start + (end - start) * fraction;
            balls.push(Ball::new(
                center.to_array(),
                first[3] + (second[3] - first[3]) * fraction,
            ));
        }
        balls.push(Ball::new([second[0], second[1], second[2]], second[3]));
    }
    balls
}
