use std::path::Path;
use std::sync::Arc;

use grana_base::sync::Cancel;
use grana_project::{Project, Source};
use grana_store::{SPILL_BUDGET, SpillStore};

use crate::format::Table;

pub(super) fn summary(path: &Path) -> Result<String, String> {
    let store = SpillStore::temporary(SPILL_BUDGET)
        .map_err(|error| format!("failed to prepare the project store: {error}"))?;
    let cancel = Cancel::new();
    let project = Project::read(path, Arc::clone(&store), &cancel, &mut |_, _| {})
        .map_err(|error| error.to_string())?;
    let (name, source) = match &project.source {
        Source::File {
            name, path, series, ..
        } => (
            name.as_str(),
            format!("file {} (series {series})", path.display()),
        ),
        Source::Remote {
            name, url, series, ..
        } => (name.as_str(), format!("remote {url} (series {series})")),
        Source::Synthetic { name } => (name.as_str(), "synthetic".to_string()),
    };
    let mut output = format!(
        "project {}\n  name {name}\n  source {source}\n",
        path.display()
    );
    let shape = &project.shape;
    output.push_str(&format!(
        "  volume {}x{}x{} voxels, spacing {}x{}x{}, dt {}, {} calibration\n",
        shape.extent[0],
        shape.extent[1],
        shape.extent[2],
        number(shape.spacing[0]),
        number(shape.spacing[1]),
        number(shape.spacing[2]),
        number(shape.frame_interval),
        format!("{:?}", shape.calibration).to_lowercase()
    ));
    let scene = &project.scene;
    let frames = scene.sets().first().map_or(0, |set| set.frames().len());
    output.push_str(&format!(
        "  time {}, {}, {}, {} derived\n",
        scene.time(),
        crate::format::noun(frames, "frame"),
        crate::format::noun(scene.channels().len(), "channel"),
        scene.derived().len()
    ));
    if !scene.channels().is_empty() {
        let mut table = Table::new(&["#", "state", "window", "opacity", "projection"]);
        for (index, channel) in scene.channels().iter().enumerate() {
            let window = channel.window();
            let state = match channel.enabled() {
                true => "on",
                false => "off",
            };
            let projection = match channel.projection() {
                grana_core::Projection::Maximum => "maximum",
                grana_core::Projection::Blend => "blend",
                grana_core::Projection::Shading => "shading",
                grana_core::Projection::Additive => "additive",
            };
            table.push([
                index.to_string(),
                state.to_string(),
                format!("{}..{}", number(window.min()), number(window.max())),
                number(channel.opacity()),
                projection.to_string(),
            ]);
        }
        output.push_str("  channels\n");
        output.push_str(&table.render_indented("    "));
    }
    if !scene.sets().is_empty() {
        let mut table = Table::new(&["#", "key", "name", "kind", "objects", "tracks"]);
        for (index, set) in scene.sets().iter().enumerate() {
            let objects: usize = set
                .frames()
                .iter()
                .flatten()
                .map(|frame| frame.objects())
                .sum();
            let tracks = set.tracks().map_or(0, |tracks| tracks.len());
            table.push([
                index.to_string(),
                set.key().as_str().to_string(),
                set.name().to_string(),
                set.kind().name().to_string(),
                objects.to_string(),
                tracks.to_string(),
            ]);
        }
        output.push_str("  sets\n");
        output.push_str(&table.render_indented("    "));
    }
    output.push_str(&format!(
        "  {}, {} figure panels, {}\n",
        crate::format::noun(project.views.len(), "view"),
        project.figure.panels.len(),
        crate::format::noun(project.localizations.len(), "localization")
    ));
    if !project.views.is_empty() {
        let mut table = Table::new(&["name", "frame", "width"]);
        for view in &project.views {
            table.push([
                view.name.clone(),
                view.time.to_string(),
                view.view.export.image.to_string(),
            ]);
        }
        output.push_str(&table.render_indented("  "));
    }
    Ok(output)
}

fn number(value: f32) -> String {
    value.to_string()
}
