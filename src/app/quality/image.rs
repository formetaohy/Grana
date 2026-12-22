use std::path::Path;

use grana_graphics::Raster;

const SSIM_WINDOW: u32 = 8;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Scores {
    ssim: f64,
    psnr_db: f64,
    mae: f64,
    correlation: f64,
    foreground: f64,
    luma: f64,
}

impl Scores {
    pub fn ssim(self) -> f64 {
        self.ssim
    }

    pub fn psnr_db(self) -> f64 {
        self.psnr_db
    }

    pub fn mae(self) -> f64 {
        self.mae
    }

    pub fn correlation(self) -> f64 {
        self.correlation
    }

    pub fn foreground(self) -> f64 {
        self.foreground
    }

    pub fn luma(self) -> f64 {
        self.luma
    }
}

pub fn compare_files(actual: &Path, reference: &Path) -> Result<Scores, String> {
    let actual = grana_graphics::read(actual)
        .map_err(|error| format!("failed to read {}: {error}", actual.display()))?;
    let reference = grana_graphics::read(reference)
        .map_err(|error| format!("failed to read {}: {error}", reference.display()))?;
    compare(&actual, &reference)
}

struct FloatImage {
    width: u32,
    height: u32,
    rgba: Vec<[f64; 4]>,
    luma: Vec<f64>,
}

impl FloatImage {
    fn of(raster: &Raster) -> Self {
        let width = raster.width();
        let height = raster.height();
        let pixels = raster.pixels();
        let count = width as usize * height as usize;
        let mut rgba = Vec::with_capacity(count);
        let mut luma = Vec::with_capacity(count);
        for pixel in pixels.as_chunks::<4>().0 {
            let alpha = f64::from(pixel[3]) / 255.0;
            let red = f64::from(pixel[0]) / 255.0 * alpha;
            let green = f64::from(pixel[1]) / 255.0 * alpha;
            let blue = f64::from(pixel[2]) / 255.0 * alpha;
            let value = 0.2126 * red + 0.7152 * green + 0.0722 * blue;
            rgba.push([red, green, blue, alpha]);
            luma.push(value);
        }
        Self {
            width,
            height,
            rgba,
            luma,
        }
    }

    fn pixel(&self, x: u32, y: u32) -> usize {
        (x + self.width * y) as usize
    }
}

fn mean(values: &[f64]) -> f64 {
    values.iter().sum::<f64>() / values.len().max(1) as f64
}

fn pearson(left: &[f64], right: &[f64]) -> f64 {
    let mean_left = mean(left);
    let mean_right = mean(right);
    let mut covariance = 0.0;
    let mut variance_left = 0.0;
    let mut variance_right = 0.0;
    for (a, b) in left.iter().zip(right) {
        let da = *a - mean_left;
        let db = *b - mean_right;
        covariance += da * db;
        variance_left += da * da;
        variance_right += db * db;
    }
    let denominator = (variance_left * variance_right).sqrt();
    if denominator <= 1.0e-12 {
        if variance_left <= 1.0e-12 && variance_right <= 1.0e-12 {
            return 1.0;
        }
        return 0.0;
    }
    (covariance / denominator).clamp(-1.0, 1.0)
}

fn ssim(actual: &FloatImage, reference: &FloatImage) -> f64 {
    let c1 = 0.01_f64.powi(2);
    let c2 = 0.03_f64.powi(2);
    let mut total = 0.0;
    let mut blocks = 0usize;
    let mut y = 0u32;
    while y < actual.height {
        let rows = (y + SSIM_WINDOW).min(actual.height) - y;
        let mut x = 0u32;
        while x < actual.width {
            let columns = (x + SSIM_WINDOW).min(actual.width) - x;
            let mut sum_a = 0.0;
            let mut sum_b = 0.0;
            for row in y..y + rows {
                for column in x..x + columns {
                    let index = actual.pixel(column, row);
                    sum_a += actual.luma[index];
                    sum_b += reference.luma[index];
                }
            }
            let count = f64::from(rows * columns);
            let mean_a = sum_a / count;
            let mean_b = sum_b / count;
            let mut var_a = 0.0;
            let mut var_b = 0.0;
            let mut covariance = 0.0;
            for row in y..y + rows {
                for column in x..x + columns {
                    let index = actual.pixel(column, row);
                    let da = actual.luma[index] - mean_a;
                    let db = reference.luma[index] - mean_b;
                    var_a += da * da;
                    var_b += db * db;
                    covariance += da * db;
                }
            }
            var_a /= count;
            var_b /= count;
            covariance /= count;
            let numerator = (2.0 * mean_a * mean_b + c1) * (2.0 * covariance + c2);
            let denominator = (mean_a * mean_a + mean_b * mean_b + c1) * (var_a + var_b + c2);
            total += numerator / denominator;
            blocks += 1;
            x += SSIM_WINDOW;
        }
        y += SSIM_WINDOW;
    }
    total / blocks.max(1) as f64
}

pub fn compare(actual: &Raster, reference: &Raster) -> Result<Scores, String> {
    if actual.size() != reference.size() {
        return Err(format!(
            "the image {}x{} and the reference {}x{} differ in size",
            actual.width(),
            actual.height(),
            reference.width(),
            reference.height()
        ));
    }
    let actual = FloatImage::of(actual);
    let reference = FloatImage::of(reference);
    let mut absolute = 0.0;
    let mut squared = 0.0;
    let mut channels = 0usize;
    for (left, right) in actual.rgba.iter().zip(&reference.rgba) {
        for channel in 0..4 {
            let difference = left[channel] - right[channel];
            absolute += difference.abs();
            squared += difference * difference;
            channels += 1;
        }
    }
    let mae = absolute / channels.max(1) as f64;
    let mse = squared / channels.max(1) as f64;
    let psnr_db = if mse <= 1.0e-12 {
        100.0
    } else {
        (-10.0 * mse.log10()).min(100.0)
    };
    let foreground = actual.luma.iter().filter(|value| **value > 0.02).count() as f64
        / actual.luma.len().max(1) as f64;
    Ok(Scores {
        ssim: ssim(&actual, &reference).clamp(-1.0, 1.0),
        psnr_db,
        mae,
        correlation: pearson(&actual.luma, &reference.luma),
        foreground,
        luma: mean(&actual.luma),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn raster(width: u32, height: u32, pixel: impl Fn(u32, u32) -> [u8; 4]) -> Raster {
        let mut pixels = Vec::with_capacity(width as usize * height as usize * 4);
        for y in 0..height {
            for x in 0..width {
                pixels.extend_from_slice(&pixel(x, y));
            }
        }
        Raster::new(width, height, pixels)
    }

    #[test]
    fn identical_images_score_perfectly() {
        let image = raster(24, 16, |x, y| {
            [(x * 9) as u8, (y * 13) as u8, ((x + y) * 5) as u8, 255]
        });
        let scores = compare(&image, &image).unwrap();
        assert!((scores.ssim() - 1.0).abs() < 1.0e-12);
        assert_eq!(scores.psnr_db(), 100.0);
        assert_eq!(scores.mae(), 0.0);
        assert!((scores.correlation() - 1.0).abs() < 1.0e-12);
    }

    #[test]
    fn blank_inverted_and_shifted_images_degrade_metrics() {
        let image = raster(32, 32, |x, y| {
            let value = if (8..24).contains(&x) && (8..24).contains(&y) {
                240
            } else {
                10
            };
            [value, value, value, 255]
        });
        let blank = Raster::solid(32, 32, [0, 0, 0, 255]);
        let scores = compare(&blank, &image).unwrap();
        assert!(scores.ssim() < 0.8, "{scores:?}");
        assert!(scores.correlation() < 0.9, "{scores:?}");
        assert_eq!(scores.foreground(), 0.0);
        let shifted = raster(32, 32, |x, y| {
            let value = if (16..32).contains(&x) && (8..24).contains(&y) {
                240
            } else {
                10
            };
            [value, value, value, 255]
        });
        let scores = compare(&shifted, &image).unwrap();
        assert!(scores.ssim() < 0.95, "{scores:?}");
        assert!(scores.mae() > 0.0, "{scores:?}");
        let error = compare(&image, &blank).map(|_| ()).and_then(|()| {
            compare(&Raster::solid(8, 8, [0; 4]), &Raster::solid(9, 8, [0; 4])).map(|_| ())
        });
        assert!(error.unwrap_err().contains("differ in size"));
    }
}
