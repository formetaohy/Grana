use glam::Vec3;
use grana_base::fault::Fault;
use grana_core::Spacing;
use grana_geometry::{Mesh, MeshVertex};
use grana_object::{
    FilamentSet, IntensityTable, ObjectAnchor, ObjectIds, SpineEdit, SpineEditKind, SpineKind,
    SpineSet, SpineStatistics, spine_bounds, spine_mesh,
};

const EPSILON_SQUARED: f32 = 1.0e-12;

pub fn detect_spines(set: &FilamentSet) -> SpineSet {
    let channels = set.intensities().channels();
    let mut vertices = Vec::<MeshVertex>::new();
    let mut indices = Vec::<u32>::new();
    let mut objects = Vec::<SpineStatistics>::new();
    let mut sources = Vec::<u32>::new();
    for (object_index, skeleton) in set.skeletons().iter().enumerate() {
        let Some(analysis) = skeleton.spines() else {
            continue;
        };
        let parent = set.id(object_index).map_or(0, |id| id.raw());
        for spine in analysis.spines() {
            let mut points = Vec::<[f32; 3]>::new();
            let mut radii = Vec::<f32>::new();
            for node in spine.points() {
                let position = [node[0], node[1], node[2]];
                if let Some(last) = points.last()
                    && Vec3::from(*last).distance_squared(Vec3::from(position)) <= EPSILON_SQUARED
                {
                    continue;
                }
                points.push(position);
                radii.push(node[3]);
            }
            if points.len() < 2 {
                continue;
            }
            let object = objects.len() as u32;
            let start = vertices.len();
            grana_geometry::push_tube(&mut vertices, &mut indices, &points, &radii, object);
            let (bounds, centroid) = spine_bounds(&vertices[start..]);
            let statistics = SpineStatistics::new(
                spine.kind(),
                spine.length(),
                spine.head_diameter(),
                spine.neck_diameter(),
                centroid,
                bounds,
            );
            objects.push(statistics);
            sources.push(parent);
        }
    }
    if objects.is_empty() {
        return SpineSet::empty(set.level(), channels);
    }
    let count = objects.len();
    let intensities = IntensityTable::new(channels, vec![None; channels * count]);
    let ids = ObjectIds::placeholder(count);
    SpineSet::new(
        set.level(),
        ids,
        Mesh::new(vertices, indices),
        objects,
        intensities,
    )
    .with_sources(sources)
}

pub fn apply_spine_edit(
    set: &SpineSet,
    edit: &SpineEdit,
    voxel: Spacing,
) -> Result<SpineSet, Fault> {
    match edit.kind() {
        SpineEditKind::Add => {
            let base = edit.base().expect("a spine addition carries a base");
            let tip = edit.tip().expect("a spine addition carries a tip");
            let neck = edit
                .neck_diameter()
                .expect("a spine addition carries a neck diameter");
            let head = edit
                .head_diameter()
                .expect("a spine addition carries a head diameter");
            let (vertices, indices) = spine_mesh(base, tip, neck, head, 0);
            let (bounds, centroid) = spine_bounds(&vertices);
            let length = f64::from(Vec3::from(tip).distance(Vec3::from(base)));
            let kind = SpineKind::classify(length, head, neck);
            let statistics = SpineStatistics::new(kind, length, head, neck, centroid, bounds);
            set.appended(statistics, vertices, indices, None)
                .map_err(|error| Fault::external(error.to_string()))
        }
        SpineEditKind::Remove | SpineEditKind::Classify => {
            let anchors = set
                .objects()
                .iter()
                .map(|statistics| ObjectAnchor::new(statistics.centroid(), statistics.bounds()))
                .collect::<Vec<_>>();
            let anchor = edit.anchor().expect("a spine edit carries an anchor");
            let resolved = grana_object::assign(&[anchor], &anchors, voxel);
            let Some(Some(index)) = resolved.first().copied() else {
                return Err(Fault::SpineEditMissing {
                    time: edit.frame(),
                    spines: set.object_count(),
                });
            };
            match edit.kind() {
                SpineEditKind::Remove => {
                    let next = set
                        .without(index)
                        .map_err(|error| Fault::external(error.to_string()))?;
                    Ok(next.unwrap_or_else(|| {
                        SpineSet::empty(set.level(), set.intensities().channels())
                    }))
                }
                SpineEditKind::Classify => {
                    let class = edit
                        .class()
                        .expect("a spine classification carries a class");
                    Ok(set.reclassified(index, class))
                }
                SpineEditKind::Add => unreachable!("an addition adds a spine"),
            }
        }
    }
}
