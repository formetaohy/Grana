use grana_core::Illumination;

use crate::nd2::lv::{Value, bool_list, list_items, unwrap_root};

#[derive(Clone, Debug)]
pub(crate) struct Attributes {
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) row_bytes: u32,
    pub(crate) components: u32,
    pub(crate) bits_in_memory: u32,
    pub(crate) frame_count: u32,
    pub(crate) compression: i64,
    pub(crate) pixel_kind: i64,
}

fn required_u32(root: &Value, key: &str) -> Result<u32, String> {
    let held = root
        .get(key)
        .ok_or_else(|| format!("ImageAttributes holds no `{key}`"))?;
    let value = held
        .as_u64()
        .ok_or_else(|| format!("ImageAttributes `{key}` is not an unsigned integer"))?;
    u32::try_from(value).map_err(|_| format!("ImageAttributes `{key}` overflows u32"))
}

fn optional_u32(root: &Value, key: &str, fallback: u32) -> Result<u32, String> {
    match root.get(key) {
        None => Ok(fallback),
        Some(held) => {
            let value = held
                .as_u64()
                .ok_or_else(|| format!("ImageAttributes `{key}` is not an unsigned integer"))?;
            u32::try_from(value).map_err(|_| format!("ImageAttributes `{key}` overflows u32"))
        }
    }
}

fn optional_i64(root: &Value, key: &str, fallback: i64) -> Result<i64, String> {
    match root.get(key) {
        None => Ok(fallback),
        Some(held) => held
            .as_i64()
            .ok_or_else(|| format!("ImageAttributes `{key}` is not an integer")),
    }
}

impl Attributes {
    pub(crate) fn from_value(value: &Value) -> Result<Self, String> {
        let root = unwrap_root(value);
        Ok(Self {
            width: required_u32(root, "uiWidth")?,
            height: required_u32(root, "uiHeight")?,
            row_bytes: optional_u32(root, "uiWidthBytes", 0)?,
            components: required_u32(root, "uiComp")?,
            bits_in_memory: required_u32(root, "uiBpcInMemory")?,
            frame_count: optional_u32(root, "uiSequenceCount", 0)?,
            compression: optional_i64(root, "eCompression", 2)?,
            pixel_kind: optional_i64(root, "ePixelType", 1)?,
        })
    }
}

fn f64_at(value: &Value, key: &str) -> Option<f64> {
    value.get(key).and_then(Value::as_f64)
}

fn str_at(value: &Value, key: &str) -> Option<String> {
    value
        .get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .map(str::to_string)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Axis {
    Position,
    Time,
    Depth,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum LoopKind {
    Time,
    XyPosition,
    ZStack,
    Spectral,
    Custom,
    NeTime,
    Other(i64),
}

impl LoopKind {
    fn from_raw(value: i64) -> Self {
        match value {
            1 => Self::Time,
            2 => Self::XyPosition,
            4 => Self::ZStack,
            6 => Self::Spectral,
            7 => Self::Custom,
            8 => Self::NeTime,
            other => Self::Other(other),
        }
    }

    fn axis(self) -> Axis {
        match self {
            Self::XyPosition => Axis::Position,
            Self::ZStack => Axis::Depth,
            _ => Axis::Time,
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) struct Loop {
    pub(crate) kind: LoopKind,
    pub(crate) count: u32,
    pub(crate) level: u32,
    pub(crate) z_step_um: Option<f64>,
    pub(crate) period_ms: Option<f64>,
    pub(crate) periods: Vec<(u32, Option<f64>)>,
    pub(crate) position_names: Vec<Option<String>>,
}

pub(crate) fn loops_from_value(value: &Value) -> Vec<Loop> {
    let mut out = Vec::new();
    let mut experiment = unwrap_root(value);
    if experiment.get("eType").is_none()
        && let Some(inner) = experiment
            .get("vMetadata")
            .filter(|inner| inner.get("eType").is_some())
    {
        experiment = inner;
    }
    if experiment.get("eType").is_some() || experiment.get("ppNextLevelEx").is_some() {
        walk(experiment, 0, &mut out);
    } else if let Value::Level(items) = experiment {
        let mut keys: Vec<&String> = items
            .iter()
            .map(|(name, _)| name)
            .filter(|name| name.starts_with("LoopNo"))
            .collect();
        keys.sort();
        for (index, key) in keys.into_iter().enumerate() {
            if let Some(node) = experiment.get(key) {
                walk(node, index as u32, &mut out);
            }
        }
    }
    out
}

fn unwrap_pars(value: &Value) -> &Value {
    match value {
        Value::Level(items) if items.len() == 1 => {
            let (key, inner) = &items[0];
            if (key == "i0000000000" || key == "no_name") && matches!(inner, Value::Level(_)) {
                inner
            } else {
                value
            }
        }
        _ => value,
    }
}

fn walk(node: &Value, level: u32, out: &mut Vec<Loop>) {
    let Some(raw_pars) = node.get("uLoopPars") else {
        return;
    };
    if matches!(raw_pars, Value::Level(items) if items.is_empty()) {
        return;
    }
    let pars = unwrap_pars(raw_pars);
    let kind = LoopKind::from_raw(node.get("eType").and_then(Value::as_i64).unwrap_or(0));
    if kind == LoopKind::Other(0) {
        return;
    }
    let declared = pars
        .get("uiCount")
        .and_then(Value::as_u64)
        .map(|count| u32::try_from(count).unwrap_or(u32::MAX));
    let mut counted = Loop {
        kind,
        count: declared.unwrap_or(0),
        level,
        z_step_um: None,
        period_ms: None,
        periods: Vec::new(),
        position_names: Vec::new(),
    };
    match kind {
        LoopKind::Time => {
            counted.period_ms = f64_at(pars, "dPeriod");
        }
        LoopKind::XyPosition => {
            let (names, invalid) = positions_from(pars, node.get("pItemValid"));
            counted.count = if names.is_empty() {
                counted.count.saturating_sub(invalid)
            } else {
                names.len() as u32
            };
            counted.position_names = names;
        }
        LoopKind::ZStack => {
            let step = f64_at(pars, "dZStep").unwrap_or(0.0);
            let low = f64_at(pars, "dZLow").unwrap_or(0.0);
            let high = f64_at(pars, "dZHigh").unwrap_or(0.0);
            counted.z_step_um = Some(if step == 0.0 && counted.count > 1 {
                (high - low).abs() / f64::from(counted.count - 1)
            } else {
                step.abs()
            });
        }
        LoopKind::NeTime => {
            let (periods, _) = periods_from(pars);
            counted.count = periods
                .iter()
                .fold(0u32, |total, (count, _)| total.saturating_add(*count));
            counted.period_ms = periods.first().and_then(|(_, period)| *period);
            counted.periods = periods;
        }
        LoopKind::Spectral => {
            if let Some(count) = pars
                .get("pPlanes")
                .and_then(|planes| planes.get("uiCount"))
                .and_then(Value::as_u64)
            {
                counted.count = u32::try_from(count).unwrap_or(u32::MAX);
            }
        }
        LoopKind::Custom | LoopKind::Other(_) => {}
    }
    if counted.count == 0 {
        return;
    }
    let child_level = if kind == LoopKind::Spectral {
        level
    } else {
        match out.last_mut() {
            None => out.push(counted),
            Some(last) if last.level < level => out.push(counted),
            Some(last) if last.level == level && last.kind == kind => {
                if last.count < counted.count {
                    *last = counted;
                }
            }
            Some(_) => {}
        }
        level + 1
    };
    if let Some(next) = node.get("ppNextLevelEx") {
        for child in list_items(next) {
            walk(child, child_level, out);
        }
    }
}

fn positions_from(pars: &Value, valid: Option<&Value>) -> (Vec<Option<String>>, u32) {
    let valid = bool_list(valid);
    let mut names: Vec<Option<String>> = if let Some(points) = pars.get("Points") {
        list_items(points)
            .into_iter()
            .map(|point| str_at(point, "dPosName").or_else(|| str_at(point, "pPosName")))
            .collect()
    } else if let Some(xs) = pars.get("dPosX") {
        let names = pars.get("pPosName").map(list_items).unwrap_or_default();
        list_items(xs)
            .into_iter()
            .enumerate()
            .map(|(index, _)| {
                names
                    .get(index)
                    .and_then(|value| value.as_str())
                    .map(str::trim)
                    .filter(|text| !text.is_empty())
                    .map(str::to_string)
            })
            .collect()
    } else {
        Vec::new()
    };
    if !valid.is_empty() {
        names = names
            .into_iter()
            .enumerate()
            .filter(|(index, _)| valid.get(*index).copied().unwrap_or(true))
            .map(|(_, name)| name)
            .collect();
    }
    let invalid = valid.iter().filter(|held| !**held).count() as u32;
    (names, invalid)
}

fn periods_from(pars: &Value) -> (Vec<(u32, Option<f64>)>, u32) {
    let periods = pars.get("pPeriod").map(list_items).unwrap_or_default();
    let valid = bool_list(pars.get("pPeriodValid"));
    let mut out = Vec::new();
    let mut invalid = 0u32;
    for (index, period) in periods.into_iter().enumerate() {
        if !valid.get(index).copied().unwrap_or(true) {
            invalid += 1;
            continue;
        }
        let period = unwrap_pars(period);
        let count = period
            .get("uiCount")
            .and_then(Value::as_u64)
            .map(|count| u32::try_from(count).unwrap_or(u32::MAX))
            .unwrap_or(0);
        if count == 0 {
            continue;
        }
        out.push((count, f64_at(period, "dPeriod")));
    }
    (out, invalid)
}

#[derive(Clone, Debug)]
pub(crate) struct FrameLayout {
    pub(crate) time_count: u32,
    pub(crate) position_count: u32,
    pub(crate) depth_count: u32,
    order: Vec<(Axis, u32)>,
}

impl FrameLayout {
    pub(crate) fn from_loops(loops: &[Loop], frame_count: u32) -> Result<Self, String> {
        let mut order: Vec<(Axis, u32)> = loops
            .iter()
            .map(|loop_| (loop_.kind.axis(), loop_.count))
            .collect();
        let product = |order: &[(Axis, u32)]| -> Option<u64> {
            order.iter().try_fold(1u64, |total: u64, (_, count)| {
                total.checked_mul(u64::from(*count))
            })
        };
        let total = product(&order).ok_or_else(|| {
            "the loop tree describes more frames than the format holds".to_string()
        })?;
        let written = u64::from(frame_count.max(1));
        if order.is_empty() {
            order = vec![(Axis::Time, frame_count.max(1))];
        } else if total > written {
            return Err(format!(
                "the loop tree describes {total} frames but the file holds {written}"
            ));
        }
        let axis_count = |axis: Axis| -> Result<u32, String> {
            let held = order
                .iter()
                .filter(|(candidate, _)| *candidate == axis)
                .try_fold(1u64, |total: u64, (_, count)| {
                    total.checked_mul(u64::from(*count))
                })
                .ok_or_else(|| {
                    "the loop tree describes more frames than the format holds".to_string()
                })?;
            u32::try_from(held).map_err(|_| {
                "the loop tree describes more frames than the format holds".to_string()
            })
        };
        Ok(Self {
            time_count: axis_count(Axis::Time)?,
            position_count: axis_count(Axis::Position)?,
            depth_count: axis_count(Axis::Depth)?,
            order,
        })
    }

    pub(crate) fn frame_count(&self) -> u32 {
        self.order
            .iter()
            .fold(1u32, |total, (_, count)| total.saturating_mul(*count))
    }

    pub(crate) fn frame_index(&self, position: u32, time: u32, depth: u32) -> u64 {
        let mut index = 0u64;
        let (mut held_position, mut held_time, mut held_depth) = (position, time, depth);
        let mut multiplier = 1u64;
        for (axis, count) in self.order.iter().rev() {
            let count = (*count).max(1);
            let slot = match axis {
                Axis::Position => &mut held_position,
                Axis::Time => &mut held_time,
                Axis::Depth => &mut held_depth,
            };
            let value = *slot % count;
            *slot /= count;
            index += u64::from(value) * multiplier;
            multiplier *= u64::from(count);
        }
        index
    }
}

#[derive(Clone, Debug, Default)]
pub(crate) struct PlaneDesc {
    pub(crate) description: Option<String>,
    pub(crate) component_count: u32,
    pub(crate) color_abgr: Option<u32>,
    pub(crate) modality_mask: Option<u64>,
    pub(crate) fluorophore: Option<String>,
    pub(crate) filter: Option<String>,
    pub(crate) optical_config: Option<String>,
}

fn first_text_in(value: &Value, keys: &[&str]) -> Option<String> {
    let Value::Level(items) = value else {
        return None;
    };
    for (key, held) in items {
        if keys.contains(&key.as_str())
            && let Some(text) = held
                .as_str()
                .map(str::trim)
                .filter(|text| !text.is_empty() && *text != "Empty")
        {
            return Some(text.to_string());
        }
    }
    for (_, held) in items {
        if let Some(found) = first_text_in(held, keys) {
            return Some(found);
        }
    }
    None
}

fn setting_configs(planes_root: &Value) -> Vec<(String, String)> {
    let Some(Value::Level(items)) = planes_root.get("sSampleSetting") else {
        return Vec::new();
    };
    items
        .iter()
        .filter_map(|(name, held)| {
            first_text_in(held, &["sOpticalConfigName"]).map(|text| (name.clone(), text))
        })
        .collect()
}

pub(crate) fn planes_from_value(value: &Value) -> Vec<PlaneDesc> {
    let root = unwrap_root(value);
    let Some(planes_root) = root.get("sPicturePlanes") else {
        return Vec::new();
    };
    let Some(planes) = planes_root
        .get("sPlaneNew")
        .or_else(|| planes_root.get("sPlane"))
    else {
        return Vec::new();
    };
    let Value::Level(items) = planes else {
        return Vec::new();
    };
    let settings = setting_configs(planes_root);
    let mut ordered: Vec<&(String, Value)> = items.iter().collect();
    ordered.sort_by_key(|(name, _)| {
        name.trim_start_matches('a')
            .parse::<u32>()
            .unwrap_or(u32::MAX)
    });
    ordered
        .into_iter()
        .map(|(entry_name, plane)| {
            let probe = plane.get("pFluorescentProbe");
            let setting_config = settings
                .iter()
                .find(|(key, _)| key == entry_name)
                .map(|(_, text)| text.clone());
            PlaneDesc {
                description: str_at(plane, "sDescription")
                    .or_else(|| str_at(plane, "sOpticalConfigName")),
                component_count: plane
                    .get("uiCompCount")
                    .and_then(Value::as_u64)
                    .map(|count| u32::try_from(count).unwrap_or(1))
                    .unwrap_or(1),
                color_abgr: plane
                    .get("uiColor")
                    .or_else(|| probe.and_then(|probe| probe.get("m_uiColor")))
                    .and_then(Value::as_u64)
                    .map(|color| color as u32),
                modality_mask: plane
                    .get("uiModalityMask")
                    .and_then(Value::as_u64)
                    .or_else(|| {
                        plane
                            .get("eModality")
                            .and_then(Value::as_i64)
                            .map(modality_mask_from_enum)
                    }),
                fluorophore: probe.and_then(|probe| str_at(probe, "m_sName")),
                filter: plane
                    .get("pFilterPath")
                    .and_then(|held| first_text_in(held, &["m_sName", "m_sUserName"])),
                optical_config: str_at(plane, "sOpticalConfigName").or(setting_config),
            }
        })
        .collect()
}

fn modality_mask_from_enum(value: i64) -> u64 {
    match value {
        0 => 0x1 | 0x100,
        1 => 0x2 | 0x100,
        2 => 0x1 | 0x200,
        3 => 0x1 | 0x400,
        4 => 0x1 | 0x800,
        5 => 0x1 | 0x1_0000 | 0x200,
        6 => 0x2 | 0x10,
        7 => 0x2 | 0x20,
        8 => 0x1 | 0x20_0000 | 0x200,
        9 | 11 => 0x1 | 0x80_0000 | 0x200,
        10 => 0x1 | 0x40_0000 | 0x200,
        12 => 0x2000,
        _ => 0x1 | 0x100,
    }
}

pub(crate) fn illumination_of(mask: Option<u64>, component_count: u32) -> Option<Illumination> {
    let mask = mask.unwrap_or(0x1 | 0x100);
    let fluorescence = mask & 0x1 != 0;
    let brightfield = mask & 0x2 != 0;
    if mask & 0x3 == 0 {
        return Some(if component_count == 3 {
            Illumination::Transmitted
        } else {
            Illumination::Fluorescence
        });
    }
    if fluorescence {
        Some(Illumination::Fluorescence)
    } else if brightfield {
        Some(Illumination::Transmitted)
    } else {
        None
    }
}

pub(crate) fn calibration_um(sequence: Option<&Value>, calibration: Option<&Value>) -> Option<f64> {
    let positive = |value: f64| (value.is_finite() && value > 0.0).then_some(value);
    sequence
        .map(unwrap_root)
        .and_then(|root| root.get("dCalibration"))
        .and_then(Value::as_f64)
        .and_then(positive)
        .or_else(|| {
            calibration
                .map(unwrap_root)
                .and_then(|root| root.get("dCalibration"))
                .and_then(Value::as_f64)
                .and_then(positive)
        })
}

pub(crate) fn time_increment_ms(loops: &[Loop]) -> Option<f64> {
    let counted = loops
        .iter()
        .find(|loop_| matches!(loop_.kind, LoopKind::Time | LoopKind::NeTime))?;
    if counted.kind == LoopKind::NeTime && counted.periods.len() > 1 {
        let first = counted.periods[0].1?;
        if counted
            .periods
            .iter()
            .all(|(_, period)| period.is_some_and(|held| (held - first).abs() < 1e-9))
        {
            return (first > 0.0).then_some(first);
        }
        return None;
    }
    counted.period_ms.filter(|period| *period > 0.0)
}
