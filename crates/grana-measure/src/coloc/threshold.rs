use super::{ColocThresholds, pearson_of};

const COSTES_EPSILON: f64 = 1.0e-4;
const COARSE_STEPS: usize = 96;
const OTSU_BINS: usize = 2048;

fn moments(pairs: &[(f32, f32)]) -> (f64, f64, f64, f64, f64) {
    let mut mean_a = 0.0f64;
    let mut mean_b = 0.0f64;
    let mut m2_a = 0.0f64;
    let mut m2_b = 0.0f64;
    let mut co = 0.0f64;
    let mut n = 0.0f64;
    for &(a, b) in pairs {
        n += 1.0;
        let a = f64::from(a);
        let b = f64::from(b);
        let dx = a - mean_a;
        let dy = b - mean_b;
        mean_a += dx / n;
        mean_b += dy / n;
        let f = (n - 1.0) / n;
        m2_a += dx * dx * f;
        m2_b += dy * dy * f;
        co += dx * dy * f;
    }
    (mean_a, mean_b, m2_a, m2_b, co)
}

fn below_pearson(pairs: &[(f32, f32)], ta: f64, tb: f64, centre: [f64; 2]) -> Option<f64> {
    let [ca, cb] = centre;
    let mut count = 0u64;
    let mut sa = 0.0f64;
    let mut sb = 0.0f64;
    let mut saa = 0.0f64;
    let mut sbb = 0.0f64;
    let mut sab = 0.0f64;
    for &(a, b) in pairs {
        if f64::from(a) < ta || f64::from(b) < tb {
            let x = f64::from(a) - ca;
            let y = f64::from(b) - cb;
            count += 1;
            sa += x;
            sb += y;
            saa += x * x;
            sbb += y * y;
            sab += x * y;
        }
    }
    if count < 2 {
        return None;
    }
    let n = count as f64;
    let var_a = saa - sa * sa / n;
    let var_b = sbb - sb * sb / n;
    if var_a <= 0.0 || var_b <= 0.0 {
        return None;
    }
    let value = (sab - sa * sb / n) / (var_a * var_b).sqrt();
    value.is_finite().then(|| value.clamp(-1.0, 1.0))
}

pub(super) fn costes(pairs: &[(f32, f32)]) -> Option<ColocThresholds> {
    if pairs.len() < 3 {
        return None;
    }
    let (mean_a, mean_b, m2_a, m2_b, co) = moments(pairs);
    let centre = [mean_a, mean_b];
    let n = pairs.len() as f64;
    let var_a = m2_a / (n - 1.0);
    let var_b = m2_b / (n - 1.0);
    let cov = co / (n - 1.0);
    if !cov.is_finite() || cov <= 0.0 || var_a <= 0.0 || var_b <= 0.0 {
        return None;
    }
    let spread = var_b - var_a;
    let slope = (spread + (spread * spread + 4.0 * cov * cov).sqrt()) / (2.0 * cov);
    let intercept = mean_b - slope * mean_a;
    if !slope.is_finite() || slope <= 0.0 || !intercept.is_finite() {
        return None;
    }
    if pearson_of(pairs).is_none_or(|r| r <= 0.0) {
        return None;
    }
    let along_a = slope > -1.0 && slope < 1.0;
    let (mut min_a, mut min_b, mut max_a, mut max_b) = (
        f64::INFINITY,
        f64::INFINITY,
        f64::NEG_INFINITY,
        f64::NEG_INFINITY,
    );
    for &(a, b) in pairs {
        let (a, b) = (f64::from(a), f64::from(b));
        min_a = min_a.min(a);
        max_a = max_a.max(a);
        min_b = min_b.min(b);
        max_b = max_b.max(b);
    }
    let pair_at = |t: f64| -> (f64, f64) {
        if along_a {
            (t, slope * t + intercept)
        } else {
            ((t - intercept) / slope, t)
        }
    };
    let t_low_candidate = if along_a {
        min_a.min((min_b - intercept) / slope)
    } else {
        min_b.min(slope * min_a + intercept)
    };
    let t_hi = if along_a { max_a } else { max_b };
    let t_min = t_low_candidate.min(t_hi - (t_hi.abs() + 1.0) * 1.0e-3);
    if (t_hi - t_min).abs() <= 0.0 || !t_min.is_finite() {
        return None;
    }
    let step = (t_hi - t_min) / COARSE_STEPS as f64;
    let mut bracket: Option<(f64, f64)> = None;
    let mut prev_t = t_hi;
    for index in 0..=COARSE_STEPS {
        let t = if index == 0 {
            t_hi
        } else {
            t_hi - step * index as f64
        };
        let (ta, tb) = pair_at(t);
        let r = below_pearson(pairs, ta, tb, centre);
        if r.is_none_or(|value| value < COSTES_EPSILON) {
            bracket = Some((t, prev_t));
            break;
        }
        prev_t = t;
    }
    let (mut t_neg, mut t_pos) = bracket?;
    for _ in 0..24 {
        let mid = 0.5 * (t_pos + t_neg);
        let (ta, tb) = pair_at(mid);
        match below_pearson(pairs, ta, tb, centre) {
            Some(value) if value >= COSTES_EPSILON => t_pos = mid,
            _ => t_neg = mid,
        }
    }
    let score = |t: f64| -> f64 {
        let (ta, tb) = pair_at(t);
        below_pearson(pairs, ta, tb, centre).map_or(f64::INFINITY, f64::abs)
    };
    let t = if score(t_neg) <= score(t_pos) {
        t_neg
    } else {
        t_pos
    };
    let (ta, tb) = pair_at(t);
    if !ta.is_finite() || !tb.is_finite() {
        return None;
    }
    Some(ColocThresholds::new(ta, tb))
}

fn otsu_channel(values: impl Iterator<Item = f32>, min: f64, max: f64) -> f64 {
    let span = max - min;
    if !span.is_finite() || span <= 0.0 {
        return min;
    }
    let mut counts = [0u64; OTSU_BINS];
    for value in values {
        let u = ((f64::from(value) - min) / span).clamp(0.0, 1.0 - 1e-12);
        let bin = (u * OTSU_BINS as f64) as usize;
        counts[bin.min(OTSU_BINS - 1)] += 1;
    }
    let total: f64 = counts.iter().map(|&c| c as f64).sum();
    if total <= 0.0 {
        return min;
    }
    let sum_all: f64 = counts
        .iter()
        .enumerate()
        .map(|(i, &c)| (i as f64 + 0.5) * c as f64)
        .sum();
    let mut weight = 0.0f64;
    let mut sum = 0.0f64;
    let mut best = -1.0f64;
    let mut split = 0usize;
    for (i, &c) in counts.iter().enumerate() {
        weight += c as f64;
        sum += (i as f64 + 0.5) * c as f64;
        let rest = total - weight;
        if weight <= 0.0 || rest <= 0.0 {
            continue;
        }
        let between = weight * rest * (sum / weight - (sum_all - sum) / rest).powi(2);
        if between > best {
            best = between;
            split = i;
        }
    }
    min + (split as f64 + 1.0) / OTSU_BINS as f64 * span
}

pub(super) fn otsu(pairs: &[(f32, f32)]) -> ColocThresholds {
    let mut min_a = f64::INFINITY;
    let mut min_b = f64::INFINITY;
    let mut max_a = f64::NEG_INFINITY;
    let mut max_b = f64::NEG_INFINITY;
    for &(a, b) in pairs {
        let (a, b) = (f64::from(a), f64::from(b));
        min_a = min_a.min(a);
        max_a = max_a.max(a);
        min_b = min_b.min(b);
        max_b = max_b.max(b);
    }
    let ta = otsu_channel(pairs.iter().map(|&(a, _)| a), min_a, max_a);
    let tb = otsu_channel(pairs.iter().map(|&(_, b)| b), min_b, max_b);
    ColocThresholds::new(ta, tb)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn costes_and_otsu_return_raw_intensity_thresholds() {
        let mut pairs = Vec::new();
        let mut state = 0x9e3779b97f4a7c15u64;
        let mut uniform = || -> f32 {
            state = state.wrapping_add(0x9e3779b97f4a7c15);
            let mut z = state;
            z = (z ^ (z >> 30)).wrapping_mul(0xbf58476d1ce4e5b9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94d049bb133111eb);
            (((z ^ (z >> 31)) >> 40) as f64 / (1u64 << 24) as f64) as f32 - 0.5
        };
        for i in 0..20_000usize {
            let u = uniform();
            let v = uniform();
            if i % 3 == 0 {
                pairs.push((20.0 + 6.0 * u, 25.0 + 6.0 * v));
            } else {
                pairs.push((220.0 + 30.0 * u, 240.0 + 28.0 * u));
            }
        }
        let c = costes(&pairs).expect("costes finds a threshold on bimodal correlated data");
        assert!(
            c.a() > 30.0 && c.a() < 210.0 && c.b() > 30.0 && c.b() < 230.0,
            "thresholds in raw units: {c:?}"
        );
        let (ta, tb) = (c.a(), c.b());
        assert!(
            below_pearson(
                &pairs,
                ta,
                tb,
                [
                    pairs.iter().map(|p| f64::from(p.0)).sum::<f64>() / pairs.len() as f64,
                    pairs.iter().map(|p| f64::from(p.1)).sum::<f64>() / pairs.len() as f64
                ]
            )
            .unwrap_or(0.0)
            .abs()
                < 0.05
        );
        let o = otsu(&pairs);
        assert!(
            o.a() >= 23.0 && o.a() < 205.0 && o.b() >= 28.0 && o.b() < 226.0,
            "otsu separates the two clusters: {o:?}"
        );
    }
}
