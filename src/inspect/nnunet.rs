use std::path::Path;

use crate::format::Table;

pub(super) fn summary(path: &Path) -> Result<String, String> {
    let dataset = grana_format::nnunet::read(path)?;
    let mut output = format!("nnunet {}\n", dataset.name());
    output.push_str(&format!(
        "  tensor {}, file ending {}, training {}, test {}\n",
        dataset.tensor_size(),
        dataset.file_ending(),
        dataset.training(),
        dataset.test()
    ));
    output.push_str(&format!("  channels {}\n", dataset.channels().len()));
    if !dataset.channels().is_empty() {
        let mut table = Table::new(&["#", "name"]);
        for (index, name) in dataset.channels() {
            table.push(vec![index.to_string(), name.clone()]);
        }
        output.push_str(&table.render_indented("    "));
    }
    output.push_str(&format!("  labels {}\n", dataset.labels().len()));
    if !dataset.labels().is_empty() {
        let mut table = Table::new(&["name", "id"]);
        for (name, id) in dataset.labels() {
            table.push(vec![name.clone(), id.to_string()]);
        }
        output.push_str(&table.render_indented("    "));
    }
    output.push_str(&format!("  samples {}\n", dataset.cases().len()));
    if !dataset.cases().is_empty() {
        let mut table = Table::new(&["split", "name", "images", "label"]);
        for case in dataset.cases() {
            let label = case.label().map_or_else(
                || "-".to_string(),
                |label| {
                    label
                        .strip_prefix(path)
                        .unwrap_or(label)
                        .display()
                        .to_string()
                },
            );
            table.push(vec![
                case.split().name().to_string(),
                case.name().to_string(),
                case.images().len().to_string(),
                label,
            ]);
        }
        output.push_str(&table.render_indented("    "));
    }
    Ok(output)
}
