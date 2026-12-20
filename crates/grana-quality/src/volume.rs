use std::path::Path;

use grana_image::{Image, Source};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Scores {
    mae: f64,
    rmse: f64,
    psnr_db: f64,
    correlation: f64,
    nrmse: f64,
}

impl Scores {
    pub fn mae(self) -> f64 {
        self.mae
    }

    pub fn rmse(self) -> f64 {
        self.rmse
    }

    pub fn psnr_db(self) -> f64 {
        self.psnr_db
    }

    pub fn correlation(self) -> f64 {
        self.correlation
    }

    pub fn nrmse(self) -> f64 {
        self.nrmse
    }
}

fn read_volume(path: &Path, channel: usize) -> Result<Vec<f64>, String> {
    let source = Source::file(path.to_path_buf());
    let image = Image::open_stored_with_cache(&source, None)
        .map_err(|error| format!("failed to open {}: {error}", path.display()))?;
    let pyramid = image.pyramid();
    if channel >= pyramid.channel_count() {
        return Err(format!(
            "{} holds {} channel(s); channel {channel} was requested",
            path.display(),
            pyramid.channel_count()
        ));
    }
    let extent = pyramid.level(0).extent();
    let ranges = [0..extent.x(), 0..extent.y(), 0..extent.z()];
    let data = image
        .read_region(0, 0, channel, &ranges, image.warp())
        .map_err(|error| format!("failed to read {}: {error}", path.display()))?;
    let mut values = Vec::with_capacity(data.voxel_count());
    for index in 0..data.voxel_count() {
        let value = data.wide_value(index);
        if !value.is_finite() {
            return Err(format!(
                "{} channel {channel} holds a non-finite voxel at index {index}",
                path.display()
            ));
        }
        values.push(value);
    }
    Ok(values)
}

pub fn compare_files(
    actual: &Path,
    actual_channel: usize,
    reference: &Path,
    reference_channel: usize,
) -> Result<Scores, String> {
    let actual_values = read_volume(actual, actual_channel)?;
    let reference_values = read_volume(reference, reference_channel)?;
    if actual_values.len() != reference_values.len() {
        return Err(format!(
            "{} holds {} voxels where {} holds {}",
            actual.display(),
            actual_values.len(),
            reference.display(),
            reference_values.len()
        ));
    }
    let count = actual_values.len();
    if count == 0 {
        return Err("a volume comparison needs at least one voxel".to_string());
    }
    let count_f = count as f64;
    let mean_actual = actual_values.iter().sum::<f64>() / count_f;
    let mean_reference = reference_values.iter().sum::<f64>() / count_f;
    let mut absolute = 0.0;
    let mut squared = 0.0;
    let mut covariance = 0.0;
    let mut variance_actual = 0.0;
    let mut variance_reference = 0.0;
    let mut minimum = f64::INFINITY;
    let mut maximum = f64::NEG_INFINITY;
    for (&left, &right) in actual_values.iter().zip(&reference_values) {
        let difference = left - right;
        absolute += difference.abs();
        squared += difference * difference;
        let left_delta = left - mean_actual;
        let right_delta = right - mean_reference;
        covariance += left_delta * right_delta;
        variance_actual += left_delta * left_delta;
        variance_reference += right_delta * right_delta;
        minimum = minimum.min(right);
        maximum = maximum.max(right);
    }
    let mae = absolute / count_f;
    let mse = squared / count_f;
    let rmse = mse.sqrt();
    let peak = (maximum - minimum).abs().max(maximum.abs());
    let psnr_db = if mse <= 1.0e-18 {
        100.0
    } else {
        let scale = if peak > 0.0 { peak } else { 1.0 };
        (10.0 * (scale * scale / mse).log10()).min(100.0)
    };
    let denominator = (variance_actual * variance_reference).sqrt();
    let correlation = if denominator <= 1.0e-18 {
        if variance_actual <= 1.0e-18 && variance_reference <= 1.0e-18 {
            1.0
        } else {
            0.0
        }
    } else {
        (covariance / denominator).clamp(-1.0, 1.0)
    };
    let span = (maximum - minimum).abs();
    let nrmse = if span > 0.0 { rmse / span } else { rmse };
    Ok(Scores {
        mae,
        rmse,
        psnr_db,
        correlation,
        nrmse,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dataset() -> std::path::PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/data/tcyx.ome.zarr")
    }

    #[test]
    fn identical_channels_score_perfectly_and_different_channels_do_not() {
        let path = dataset();
        let identical = compare_files(&path, 0, &path, 0).unwrap();
        assert_eq!(identical.mae(), 0.0);
        assert_eq!(identical.rmse(), 0.0);
        assert_eq!(identical.psnr_db(), 100.0);
        assert!((identical.correlation() - 1.0).abs() < 1.0e-12);
        let different = compare_files(&path, 1, &path, 0).unwrap();
        assert!(different.mae() > 0.0);
        assert!(different.correlation() < 1.0);
        assert!(compare_files(&path, 2, &path, 0).is_err());
    }
}
