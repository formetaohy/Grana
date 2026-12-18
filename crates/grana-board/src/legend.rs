use grana_figure::LegendDomain;
use grana_i18n::Language;
use grana_measure::with_unit;
use grana_scene::Scene;

use crate::{LegendItem, LegendKind};

const RAMP_STOPS: usize = 16;

pub fn legends(scene: &Scene, language: Language) -> Result<Vec<LegendItem>, grana_i18n::Fault> {
    let source = grana_figure::legends(scene, language)?;
    Ok(of(&source))
}

fn of(source: &[grana_figure::Legend]) -> Vec<LegendItem> {
    source
        .iter()
        .map(|legend| LegendItem {
            title: legend.title.clone(),
            kind: match &legend.domain {
                LegendDomain::Scale {
                    palette,
                    reversed,
                    extent,
                    unit,
                    decimals,
                } => LegendKind::Ramp {
                    colors: (0..RAMP_STOPS)
                        .map(|index| {
                            let position = (index as f32 + 0.5) / RAMP_STOPS as f32;
                            let position = if *reversed { 1.0 - position } else { position };
                            palette.sample(position)
                        })
                        .collect(),
                    low: with_unit(extent.0 as f64, *unit, usize::from(*decimals)),
                    high: with_unit(extent.1 as f64, *unit, usize::from(*decimals)),
                },
                LegendDomain::Categorical { colors } => LegendKind::Swatches {
                    colors: colors.clone(),
                },
                LegendDomain::Categories { entries } => LegendKind::Categories {
                    entries: entries
                        .iter()
                        .map(|entry| (entry.label.clone(), entry.color))
                        .collect(),
                },
            },
        })
        .collect()
}

pub fn merge(target: &mut Vec<LegendItem>, source: Vec<LegendItem>) {
    for item in source {
        if !target.contains(&item) {
            target.push(item);
        }
    }
}
