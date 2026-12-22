use glam::Vec3;
use grana_base::fault::Fault;
use grana_core::Spacing;
use grana_geometry::{Ball, Bounds, Union};
use grana_object::{
    FilamentEdit, FilamentEditKind, FilamentSet, FilamentStatistics, FilamentTopology,
    ObjectAnchor, Skeleton,
};

pub fn apply(set: &FilamentSet, edit: &FilamentEdit, voxel: Spacing) -> Result<FilamentSet, Fault> {
    if edit.kind() == FilamentEditKind::Draw && edit.object().is_none() {
        let skeleton = edit.apply_skeleton(&Skeleton::default())?;
        let (statistics, vertices, indices) = shape(&skeleton, edit)?;
        return set
            .with_appended(skeleton, statistics, vertices, indices)
            .map_err(|error| Fault::external(error.to_string()));
    }
    let anchors = set
        .objects()
        .iter()
        .map(|statistics| ObjectAnchor::new(statistics.centroid(), statistics.bounds()))
        .collect::<Vec<_>>();
    let object = edit.object().expect("a filament edit names its object");
    let resolved = grana_object::assign(&[object], &anchors, voxel);
    let Some(Some(index)) = resolved.first().copied() else {
        return Err(Fault::FilamentEditMissing {
            time: edit.frame(),
            filaments: set.object_count(),
        });
    };
    let skeleton = edit.apply_skeleton(&set.skeletons()[index])?;
    let (statistics, vertices, indices) = shape(&skeleton, edit)?;
    set.replace_object(index, skeleton, statistics, vertices, indices)
        .map_err(|error| Fault::external(error.to_string()))
}

fn shape(
    skeleton: &Skeleton,
    edit: &FilamentEdit,
) -> Result<
    (
        FilamentStatistics,
        Vec<grana_geometry::MeshVertex>,
        Vec<u32>,
    ),
    Fault,
> {
    let measures = skeleton.measures();
    if !(measures.length() > 0.0 && measures.diameter() > 0.0) {
        return Err(Fault::FilamentEditEmpty {
            verb: edit.kind().verb().to_string(),
            frame: edit.frame(),
        });
    }
    let balls = balls(skeleton);
    let union = Union::new(balls).ok_or(Fault::FilamentTooDense { object: 0 })?;
    let volume = union.volume();
    if !(volume.is_finite() && volume > 0.0) {
        return Err(Fault::FilamentEditEmpty {
            verb: edit.kind().verb().to_string(),
            frame: edit.frame(),
        });
    }
    let topology = topology(skeleton);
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
    Ok((statistics, vertices, indices))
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

#[cfg(test)]
mod tests {
    use super::*;
    use grana_geometry::Mesh;
    use grana_object::{IntensityTable, ObjectIds};

    #[test]
    fn drawn_filaments_generate_geometry_and_measurements() {
        let set = FilamentSet::new(
            0,
            ObjectIds::empty(),
            Mesh::new(Vec::new(), Vec::new()),
            Vec::new(),
            Vec::new(),
            IntensityTable::empty(1),
        );
        let voxel = Spacing::new(1.0, 1.0, 1.0);
        let root = FilamentEdit::draw(
            0,
            vec![[-2.0, 0.0, 0.0], [0.0, 0.0, 0.0], [2.0, 0.0, 0.0]],
            0.5,
        )
        .unwrap();
        let set = apply(&set, &root, voxel).unwrap();
        assert_eq!(set.object_count(), 1);
        assert!(set.objects()[0].length() > 3.9);
        assert!(set.geometry().is_ok());
        let anchor = ObjectAnchor::new(set.objects()[0].centroid(), set.objects()[0].bounds());
        let branch = FilamentEdit::draw_branch(
            0,
            anchor,
            [0.0, 0.0, 0.0],
            vec![[0.0, 2.0, 0.0], [0.0, 4.0, 0.0]],
            0.4,
        )
        .unwrap();
        let set = apply(&set, &branch, voxel).unwrap();
        assert_eq!(set.object_count(), 1);
        assert_eq!(set.objects()[0].branches(), 2);
        assert!(set.objects()[0].length() > 7.5);
    }
}
