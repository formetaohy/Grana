#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Pearson {
    count: u64,
    sum_a: f64,
    sum_b: f64,
    sum_aa: f64,
    sum_bb: f64,
    sum_ab: f64,
    mean_a: f64,
    mean_b: f64,
    m2_a: f64,
    m2_b: f64,
    co: f64,
}

impl Pearson {
    pub(crate) fn from_sums(count: u64, sums: [f64; 5]) -> Self {
        let [sum_a, sum_b, sum_aa, sum_bb, sum_ab] = sums;
        assert!(
            sums.iter().all(|value| value.is_finite()),
            "a pair of channels accumulates finite sums"
        );
        let n = count as f64;
        let (mean_a, mean_b, m2_a, m2_b, co) = if count > 0 {
            let mean_a = sum_a / n;
            let mean_b = sum_b / n;
            (
                mean_a,
                mean_b,
                (sum_aa - n * mean_a * mean_a).max(0.0),
                (sum_bb - n * mean_b * mean_b).max(0.0),
                sum_ab - n * mean_a * mean_b,
            )
        } else {
            (0.0, 0.0, 0.0, 0.0, 0.0)
        };
        Self {
            count,
            sum_a,
            sum_b,
            sum_aa,
            sum_bb,
            sum_ab,
            mean_a,
            mean_b,
            m2_a,
            m2_b,
            co,
        }
    }

    pub(crate) fn count(self) -> u64 {
        self.count
    }

    pub(crate) fn sums(self) -> [f64; 5] {
        [
            self.sum_a,
            self.sum_b,
            self.sum_aa,
            self.sum_bb,
            self.sum_ab,
        ]
    }

    pub(crate) fn push(&mut self, a: f64, b: f64) {
        self.count += 1;
        let n = self.count as f64;
        let factor = (n - 1.0) / n;
        let dx = a - self.mean_a;
        let dy = b - self.mean_b;
        self.mean_a += dx / n;
        self.mean_b += dy / n;
        self.m2_a += dx * dx * factor;
        self.m2_b += dy * dy * factor;
        self.co += dx * dy * factor;
        self.sum_a += a;
        self.sum_b += b;
        self.sum_aa += a * a;
        self.sum_bb += b * b;
        self.sum_ab += a * b;
    }

    pub(crate) fn merge(&mut self, other: &Self) {
        if other.count == 0 {
            return;
        }
        if self.count == 0 {
            *self = *other;
            return;
        }
        let n1 = self.count as f64;
        let n2 = other.count as f64;
        let n = n1 + n2;
        let da = other.mean_a - self.mean_a;
        let db = other.mean_b - self.mean_b;
        self.m2_a += other.m2_a + da * da * n1 * n2 / n;
        self.m2_b += other.m2_b + db * db * n1 * n2 / n;
        self.co += other.co + da * db * n1 * n2 / n;
        self.mean_a += da * n2 / n;
        self.mean_b += db * n2 / n;
        self.count += other.count;
        self.sum_a += other.sum_a;
        self.sum_b += other.sum_b;
        self.sum_aa += other.sum_aa;
        self.sum_bb += other.sum_bb;
        self.sum_ab += other.sum_ab;
    }

    pub(crate) fn value(self) -> Option<f64> {
        if self.count < 2 || self.m2_a <= 0.0 || self.m2_b <= 0.0 {
            return None;
        }
        let value = self.co / (self.m2_a * self.m2_b).sqrt();
        value.is_finite().then(|| value.clamp(-1.0, 1.0))
    }
}

#[cfg(test)]
mod tests {
    use super::Pearson;

    #[test]
    fn pearson_survives_large_offsets_and_chunk_merges() {
        let mut all = Pearson::default();
        let mut chunks = [Pearson::default(); 4];
        let mut reference = Vec::new();
        for i in 0..20_000usize {
            let x = 60000.0 + (i % 97) as f64 * 0.25 + ((i * 37 % 53) as f64 - 26.0) * 0.5;
            let y = 61000.0 + 1.03 * (x - 60000.0) + ((i * 19 % 41) as f64 - 20.0) * 0.2;
            all.push(x, y);
            chunks[i % 4].push(x, y);
            reference.push((x, y));
        }
        let mut merged = chunks[0];
        for chunk in &chunks[1..] {
            merged.merge(chunk);
        }
        let mean_x = reference.iter().map(|p| p.0).sum::<f64>() / reference.len() as f64;
        let mean_y = reference.iter().map(|p| p.1).sum::<f64>() / reference.len() as f64;
        let mut co = 0.0;
        let mut vx = 0.0;
        let mut vy = 0.0;
        for &(x, y) in &reference {
            co += (x - mean_x) * (y - mean_y);
            vx += (x - mean_x).powi(2);
            vy += (y - mean_y).powi(2);
        }
        let exact = co / (vx * vy).sqrt();
        assert!((all.value().unwrap() - exact).abs() < 1.0e-12);
        assert!((merged.value().unwrap() - exact).abs() < 1.0e-12);
    }
}
