use grana_image::Plate;

use crate::format::Table;

pub(super) fn summary(plate: &Plate) -> Result<String, String> {
    let mut output = format!("{} {}\n", plate.format(), plate.name());
    if let Some(id) = plate.id() {
        output.push_str(&format!("  id {id}\n"));
    }
    if let Some(kind) = plate.plate_type() {
        output.push_str(&format!("  type {kind}\n"));
    }
    let mut parts = vec![
        format!("{} rows x {} columns", plate.rows(), plate.columns()),
        crate::format::noun(plate.wells().len(), "well"),
        crate::format::noun(plate.len(), "field"),
    ];
    if plate.planes_expected() > 0 {
        parts.push(crate::format::noun(
            plate.planes_expected() as usize,
            "plane",
        ));
        if plate.planes_absent() > 0 {
            parts.push(format!("{} absent", plate.planes_absent()));
        }
        if plate.planes_missing() > 0 {
            parts.push(format!("{} missing", plate.planes_missing()));
        }
    }
    parts.push(match plate.complete() {
        true => "complete".to_string(),
        false => "incomplete".to_string(),
    });
    output.push_str(&format!("  plate {}\n", parts.join(", ")));
    if !plate.is_empty() {
        match plate
            .fields()
            .iter()
            .find(|field| field.planes_missing() == 0)
        {
            Some(field) => {
                let source = plate
                    .field_source(field.series())
                    .map_err(|error| error.to_string())?;
                let image = grana_image::Image::open_metadata(&source)
                    .map_err(|error| error.to_string())?;
                super::dataset::image_summary(&mut output, &image);
            }
            None => output.push_str("  volume unavailable: no complete field on disk\n"),
        }
    }
    if !plate.wells().is_empty() {
        let missing = plate.wells().iter().any(|well| well.planes_missing() > 0);
        let mut table = match missing {
            true => Table::new(&["well", "fields", "series", "missing"]),
            false => Table::new(&["well", "fields", "series"]),
        };
        for well in plate.wells() {
            let series = match well.fields().is_empty() {
                true => "-".to_string(),
                false => well
                    .fields()
                    .iter()
                    .map(|field| field.series().to_string())
                    .collect::<Vec<_>>()
                    .join(","),
            };
            let mut row = vec![
                well.label().to_string(),
                well.fields().len().to_string(),
                series,
            ];
            if missing {
                row.push(well.planes_missing().to_string());
            }
            table.push(row);
        }
        output.push_str(&table.render_indented("  "));
    }
    Ok(output)
}
