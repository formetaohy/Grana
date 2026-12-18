use nalgebra::DMatrix;
use nalgebra::linalg::SVD;

const CUTOFF: f32 = 1.0e-6;

#[derive(Clone, Debug, PartialEq)]
pub struct Dye {
    name: String,
    spectra: Vec<f32>,
}

impl Dye {
    pub fn new(name: impl Into<String>, spectra: Vec<f32>) -> Self {
        let name = name.into();
        assert!(
            !name.trim().is_empty(),
            "a dye carries a name for its display"
        );
        assert!(
            !spectra.is_empty(),
            "a dye bleeds into at least one acquisition channel"
        );
        assert!(
            spectra.iter().all(|value| value.is_finite()),
            "a dye spectrum holds only finite weights"
        );
        Self { name, spectra }
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn spectra(&self) -> &[f32] {
        &self.spectra
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Unmix {
    dyes: Vec<Dye>,
}

impl Unmix {
    pub fn new(dyes: Vec<Dye>, channels: usize) -> Self {
        assert!(dyes.len() >= 2, "an unmixing separates at least two dyes");
        assert!(
            dyes.len() <= channels,
            "an unmixing separates at most one dye per acquisition channel"
        );
        for dye in &dyes {
            assert!(
                dye.spectra.len() == channels,
                "every dye spectrum spans every acquisition channel"
            );
        }
        assert!(
            !dyes
                .iter()
                .enumerate()
                .any(|(index, dye)| dyes[..index].iter().any(|earlier| earlier.name == dye.name)),
            "the dyes of an unmixing carry distinct names"
        );
        Self { dyes }
    }

    pub fn channels(&self) -> usize {
        self.dyes[0].spectra.len()
    }

    pub fn dyes(&self) -> &[Dye] {
        &self.dyes
    }

    pub fn solve(&self) -> Option<Vec<Vec<(usize, f32)>>> {
        let rows = self.dyes.len();
        let columns = self.channels();
        let mut mixing = DMatrix::zeros(rows, columns);
        for (row, dye) in self.dyes.iter().enumerate() {
            for (column, weight) in dye.spectra.iter().enumerate() {
                mixing[(row, column)] = f64::from(*weight);
            }
        }
        let scale = mixing.norm();
        if scale <= 0.0 {
            return None;
        }
        let epsilon = f64::EPSILON * rows.max(columns) as f64 * scale;
        let decomposed = SVD::new(mixing.clone(), true, true);
        let tolerance = decomposed
            .singular_values
            .iter()
            .copied()
            .fold(0.0f64, f64::max)
            * f64::EPSILON
            * rows.max(columns) as f64;
        if decomposed
            .singular_values
            .iter()
            .any(|value| *value <= tolerance)
        {
            return None;
        }
        let inverse = decomposed.pseudo_inverse(epsilon).ok()?;
        let mut weights = Vec::with_capacity(rows);
        for row in 0..rows {
            let row_weights = (0..columns)
                .map(|column| inverse[(column, row)] as f32)
                .collect::<Vec<_>>();
            if row_weights.iter().any(|weight| !weight.is_finite()) {
                return None;
            }
            let dominant = row_weights
                .iter()
                .copied()
                .map(f32::abs)
                .fold(0.0f32, f32::max);
            if dominant <= CUTOFF {
                return None;
            }
            let terms = row_weights
                .iter()
                .enumerate()
                .filter(|(_, weight)| weight.abs() > CUTOFF)
                .map(|(channel, weight)| (channel, *weight))
                .collect::<Vec<_>>();
            weights.push(terms);
        }
        Some(weights)
    }
}
