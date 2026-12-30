use grana_image::SpatialInventory;

use crate::format::Table;

const SPATIAL_TABLE_MEMORY_HINT: u64 = 512 << 20;

fn names(values: &[String]) -> String {
    match values.is_empty() {
        true => "-".to_string(),
        false => values.join(", "),
    }
}

pub(super) fn append(output: &mut String, inventory: &SpatialInventory) {
    output.push_str("  spatial\n");
    output.push_str(&format!("    images {}\n", names(inventory.images())));
    output.push_str(&format!("    labels {}\n", names(inventory.labels())));
    output.push_str(&format!("    shapes {}\n", names(inventory.shapes())));
    output.push_str(&format!("    points {}\n", names(inventory.points())));
    let tables = inventory.tables();
    let table_names = tables
        .iter()
        .map(|table| table.name().to_string())
        .collect::<Vec<_>>();
    output.push_str(&format!("    tables {}\n", names(&table_names)));
    if !tables.is_empty() {
        let mut table = Table::new(&[
            "#", "name", "rows", "vars", "x", "obs", "var", "layers", "obsm", "uns", "bytes",
        ]);
        for (index, entry) in tables.iter().enumerate() {
            let x = entry.x().map_or_else(
                || "-".to_string(),
                |(rows, columns)| format!("{rows}x{columns}"),
            );
            table.push([
                index.to_string(),
                entry.name().to_string(),
                entry.rows().to_string(),
                entry.vars().to_string(),
                x,
                names(entry.obs_columns()),
                names(entry.var_columns()),
                names(entry.layers()),
                names(entry.obsm()),
                names(entry.uns()),
                crate::format::bytes(entry.estimated_bytes()),
            ]);
        }
        output.push_str(&table.render_indented("    "));
        for entry in tables {
            if entry.estimated_bytes() > SPATIAL_TABLE_MEMORY_HINT {
                output.push_str(&format!(
                    "    notice table {} is {} (limit {}); query obs with --columns/--limit\n",
                    entry.name(),
                    crate::format::bytes(entry.estimated_bytes()),
                    crate::format::bytes(SPATIAL_TABLE_MEMORY_HINT)
                ));
            }
        }
    }
    for notice in inventory.notices() {
        output.push_str(&format!("    notice {notice}\n"));
    }
}
