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

#[cfg(test)]
mod tests {
    use super::*;

    fn dye(name: &str, spectra: &[f32]) -> Dye {
        Dye::new(name, spectra.to_vec())
    }

    #[test]
    fn the_identity_matrix_unmixes_to_the_unit_basis() {
        let unmix = Unmix::new(vec![dye("dapi", &[1.0, 0.0]), dye("gfp", &[0.0, 1.0])], 2);
        let rows = unmix.solve().expect("the identity matrix separates");
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0], vec![(0, 1.0)]);
        assert_eq!(rows[1], vec![(1, 1.0)]);
    }

    #[test]
    fn a_permutation_matrix_unmixes_to_a_permutation() {
        let unmix = Unmix::new(
            vec![
                dye("green", &[0.0, 1.0, 0.0]),
                dye("blue", &[1.0, 0.0, 0.0]),
                dye("red", &[0.0, 0.0, 1.0]),
            ],
            3,
        );
        let rows = unmix.solve().expect("a permutation matrix separates");
        assert_eq!(rows[0], vec![(1, 1.0)]);
        assert_eq!(rows[1], vec![(0, 1.0)]);
        assert_eq!(rows[2], vec![(2, 1.0)]);
    }

    #[test]
    fn a_well_conditioned_mixing_matrix_recovers_the_pure_signal() {
        let mixing = [[0.9, 0.1], [0.2, 0.8]];
        let unmix = Unmix::new(vec![dye("dapi", &mixing[0]), dye("gfp", &mixing[1])], 2);
        let rows = unmix.solve().expect("a full rank mixing matrix separates");
        let pure = [3.0f32, 7.0f32];
        let signal = [0usize, 1].map(|channel| {
            (0..2)
                .map(|dye| mixing[dye][channel] * pure[dye])
                .sum::<f32>()
        });
        for (dye, expected) in pure.iter().enumerate() {
            let recovered = rows[dye]
                .iter()
                .map(|(channel, weight)| weight * signal[*channel])
                .sum::<f32>();
            assert!(
                (recovered - expected).abs() < 1.0e-3,
                "the unmixed intensity {recovered} recovers {expected}"
            );
        }
        for (row, terms) in rows.iter().enumerate() {
            for (dye_index, spectrum) in mixing.iter().enumerate() {
                let composed = terms
                    .iter()
                    .map(|(channel, weight)| weight * spectrum[*channel])
                    .sum::<f32>();
                let expected = if row == dye_index { 1.0 } else { 0.0 };
                assert!(
                    (composed - expected).abs() < 1.0e-3,
                    "the unmixed weights composed with the mixing matrix near the unit basis"
                );
            }
        }
    }

    #[test]
    fn a_rank_deficient_mixing_matrix_refuses_to_unmix() {
        let unmix = Unmix::new(vec![dye("one", &[0.5, 0.5]), dye("two", &[0.5, 0.5])], 2);
        assert!(
            unmix.solve().is_none(),
            "identical spectra cannot be told apart"
        );
    }

    #[test]
    fn a_zero_dye_refuses_to_unmix() {
        let unmix = Unmix::new(vec![dye("zero", &[0.0, 0.0]), dye("gfp", &[0.2, 0.8])], 2);
        assert!(
            unmix.solve().is_none(),
            "a dye without signal unmixes to nothing"
        );
    }

    #[test]
    fn an_overdetermined_mixing_matrix_separates_fewer_dyes_than_channels() {
        let unmix = Unmix::new(
            vec![dye("dapi", &[0.9, 0.1, 0.0]), dye("gfp", &[0.1, 0.8, 0.3])],
            3,
        );
        let rows = unmix
            .solve()
            .expect("two dyes separate across three channels");
        assert_eq!(rows.len(), 2);
        assert!(
            rows[0].iter().any(|(channel, _)| *channel == 0),
            "the first dye reads the channels it bleeds into"
        );
    }

    #[test]
    #[should_panic(expected = "at least two dyes")]
    fn one_dye_never_unmixes() {
        let _ = Unmix::new(vec![dye("gfp", &[0.2, 0.8])], 2);
    }

    #[test]
    #[should_panic(expected = "at most one dye per acquisition channel")]
    fn more_dyes_than_channels_never_unmix() {
        let _ = Unmix::new(
            vec![
                dye("one", &[1.0, 0.0]),
                dye("two", &[0.0, 1.0]),
                dye("three", &[0.5, 0.5]),
            ],
            2,
        );
    }

    #[test]
    #[should_panic(expected = "spans every acquisition channel")]
    fn a_short_spectrum_never_unmixes() {
        let _ = Unmix::new(vec![dye("one", &[1.0]), dye("two", &[0.0, 1.0])], 2);
    }

    #[test]
    #[should_panic(expected = "distinct names")]
    fn repeated_dye_names_never_unmix() {
        let _ = Unmix::new(vec![dye("same", &[1.0, 0.0]), dye("same", &[0.0, 1.0])], 2);
    }

    #[test]
    #[should_panic(expected = "finite weights")]
    fn a_non_finite_spectrum_never_unmixes() {
        let _ = dye("nan", &[f32::NAN, 1.0]);
    }
}
