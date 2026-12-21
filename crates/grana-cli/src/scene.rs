use grana_format::zarr::{SceneInfo, SceneTransform};

fn endpoint(path: &str, name: &str) -> String {
    match path.is_empty() {
        true => name.to_string(),
        false => format!("{path}:{name}"),
    }
}

fn transform_endpoints(transform: &SceneTransform) -> (String, String) {
    (
        endpoint(transform.input_path(), transform.input_name()),
        endpoint(transform.output_path(), transform.output_name()),
    )
}

pub(crate) fn append(output: &mut String, indent: &str, scene: &SceneInfo) {
    output.push_str(&format!(
        "{indent}scene: {}, {}, {}\n",
        crate::format::noun(scene.systems().len(), "coordinate system"),
        crate::format::noun(scene.transforms().len(), "transform"),
        crate::format::noun(scene.members().len(), "member")
    ));
    let inner = format!("{indent}  ");
    for system in scene.systems() {
        let axes = system
            .axes()
            .iter()
            .map(|axis| axis.label())
            .collect::<Vec<_>>()
            .join(", ");
        output.push_str(&format!("{inner}system {}: {axes}\n", system.name()));
    }
    for transform in scene.transforms() {
        let (from, to) = transform_endpoints(transform);
        output.push_str(&format!(
            "{inner}transform {from} -> {to}: {}\n",
            transform.steps().join(", ")
        ));
    }
    for member in scene.members() {
        let state = match member.connected() {
            true => "ok",
            false => "disconnected",
        };
        output.push_str(&format!(
            "{inner}member {} -> {} {state}\n",
            member.path(),
            member.system()
        ));
    }
}
