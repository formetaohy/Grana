wit_bindgen::generate!({
    path: "../grana-plugin-api/wit/plugin.wit",
    world: "plugin",
});

use exports::grana::plugin::{channel, measure, transform};

struct Guest;

fn param(params: &[f32], index: usize, fallback: f32) -> f32 {
    params.get(index).copied().unwrap_or(fallback)
}

impl channel::Guest for Guest {
    fn process(values: Vec<f32>, params: Vec<f32>) -> Result<Vec<f32>, String> {
        let gain = param(&params, 0, 1.0);
        let offset = param(&params, 1, 0.0);
        if !gain.is_finite() || !offset.is_finite() {
            return Err("the reference plugin needs finite gain and offset".to_string());
        }
        Ok(values.iter().map(|value| value * gain + offset).collect())
    }
}

impl transform::Guest for Guest {
    fn transform(
        spots: Vec<transform::SpotData>,
        params: Vec<f32>,
    ) -> Result<Vec<transform::SpotData>, String> {
        let shift = [param(&params, 0, 0.0), param(&params, 1, 0.0), param(&params, 2, 0.0)];
        let minimum = param(&params, 3, 0.0);
        let scale = param(&params, 4, 1.0);
        if shift.iter().any(|value| !value.is_finite()) || !minimum.is_finite() || !scale.is_finite() {
            return Err("the reference plugin needs finite shift, threshold and scale".to_string());
        }
        let mut moved = Vec::with_capacity(spots.len());
        for spot in spots {
            let radius = spot.radius * scale;
            if spot.radius < minimum || radius <= 0.0 {
                continue;
            }
            moved.push(transform::SpotData {
                id: spot.id,
                frame: spot.frame,
                position: (
                    spot.position.0 + shift[0],
                    spot.position.1 + shift[1],
                    spot.position.2 + shift[2],
                ),
                radius,
            });
        }
        Ok(moved)
    }
}

impl measure::Guest for Guest {
    fn measure(
        rows: Vec<measure::MeasureData>,
        params: Vec<f32>,
    ) -> Result<Vec<f32>, String> {
        let volume = param(&params, 0, 1.0);
        let reach = param(&params, 1, 0.0);
        if [volume, reach].iter().any(|value| !value.is_finite()) {
            return Err("the reference plugin needs finite weights".to_string());
        }
        Ok(rows
            .iter()
            .map(|row| {
                volume * row.volume + reach * (row.position.0 + row.position.1 + row.position.2)
            })
            .collect())
    }
}

export!(Guest);
