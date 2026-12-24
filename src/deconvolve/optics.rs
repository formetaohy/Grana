use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use grana_core::Spacing;
use grana_optics::{Psf, PsfParams};

use crate::Error;

const DEFAULT_IMMERSION: f32 = 1.33;
const DEFAULT_SAMPLE: f32 = 1.33;
const DEFAULT_DEPTH: f32 = 0.0;

pub(super) struct Optics<'a> {
    pub psf: &'a [String],
    pub na: &'a [String],
    pub wavelength: &'a [String],
    pub immersion: &'a [String],
    pub sample: &'a [String],
    pub depth: &'a [String],
}

#[derive(Debug)]
pub(super) struct Channel {
    psf: Psf,
    params: Option<PsfParams>,
    source: String,
}

impl Channel {
    pub(super) fn psf(&self) -> &Psf {
        &self.psf
    }

    pub(super) fn fields(
        &self,
        channel: u32,
        spacing: Spacing,
        planes: u32,
    ) -> Vec<(&'static str, String)> {
        let bank = self.psf.bank(spacing, planes);
        let layers = bank.layers();
        let band = bank.band();
        let mut fields = vec![("ch", channel.to_string()), ("src", self.source.clone())];
        if let Some(params) = self.params {
            fields.push(("na", params.numerical_aperture().to_string()));
            fields.push(("wl", params.wavelength().to_string()));
            fields.push(("imm", params.immersion().to_string()));
            fields.push(("smp", params.sample().to_string()));
            fields.push(("depth", params.depth().to_string()));
        }
        fields.push(("planes", planes.to_string()));
        fields.push(("layers", layers.to_string()));
        fields.push(("band", band.to_string()));
        fields
    }

    pub(super) fn describe(&self, channel: u32, spacing: Spacing, planes: u32) -> String {
        let bank = self.psf.bank(spacing, planes);
        let layers = bank.layers();
        let band = bank.band();
        match self.params {
            Some(params) => format!(
                "channel {channel}: {} source, na {}, wavelength {} um, immersion {}, sample {}, depth {} um, {planes} planes, {}, band {band}",
                self.source,
                params.numerical_aperture(),
                params.wavelength(),
                params.immersion(),
                params.sample(),
                params.depth(),
                crate::format::noun(layers as usize, "layer")
            ),
            None => format!(
                "channel {channel}: {} source, {planes} planes, {}, band {band}",
                self.source,
                crate::format::noun(layers as usize, "layer")
            ),
        }
    }
}

pub(super) type Table = BTreeMap<u32, Channel>;

fn hex(bytes: &[u8]) -> String {
    let mut text = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        use std::fmt::Write;
        let _ = write!(text, "{byte:02x}");
    }
    text
}

fn parse_psf_entries(
    entries: &[String],
) -> Result<(Option<PathBuf>, BTreeMap<u32, PathBuf>), Error> {
    let mut bare = None;
    let mut mapped = BTreeMap::new();
    for entry in entries {
        let trimmed = entry.trim();
        if trimmed.is_empty() {
            return Err(Error::invalid_hint(
                "--psf needs a path or CHANNEL=FILE",
                "pass --psf <file> or --psf CHANNEL=FILE",
            ));
        }
        let mapping = trimmed.split_once('=').and_then(|(left, right)| {
            left.trim()
                .parse::<u32>()
                .ok()
                .map(|channel| (channel, right.trim().to_string()))
        });
        if let Some((channel, file)) = mapping {
            if file.is_empty() {
                return Err(Error::invalid_hint(
                    format!("--psf {channel}= names no file"),
                    "pass --psf CHANNEL=FILE with a .toml or PSF image path",
                ));
            }
            if mapped.insert(channel, PathBuf::from(file)).is_some() {
                return Err(Error::invalid_hint(
                    format!("--psf maps channel {channel} twice"),
                    "map each channel to one psf file",
                ));
            }
        } else if bare.is_some() {
            return Err(Error::invalid_hint(
                "only one unmapped --psf file can be given",
                "map extra psf files with --psf CHANNEL=FILE",
            ));
        } else {
            bare = Some(PathBuf::from(trimmed));
        }
    }
    Ok((bare, mapped))
}

fn read_psf(path: &Path) -> Result<(Psf, String), Error> {
    let is_toml = path
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("toml"));
    let bytes = std::fs::read(path).map_err(|error| {
        Error::hinted(
            format!(
                "failed to read the point spread function {}: {error}",
                path.display()
            ),
            "pass an existing psf toml file or psf image volume to --psf",
        )
        .coded(crate::Code::Input)
    })?;
    let digest = hex(&grana_file::sha256_bytes(&bytes));
    if is_toml {
        let psf = Psf::read_file(path).map_err(|detail| {
            Error::hinted(
                format!(
                    "failed to read the point spread function {}: {detail}",
                    path.display()
                ),
                "fix the psf toml file; run grana validate on it",
            )
            .coded(crate::Code::Input)
        })?;
        return Ok((psf, format!("file:{digest}")));
    }
    let psf = read_psf_image(path)?;
    Ok((psf, format!("image:{digest}")))
}

fn read_psf_image(path: &Path) -> Result<Psf, Error> {
    let image = grana_image::Image::open_stored_with_cache(
        &grana_image::Source::file(path.to_path_buf()),
        None,
    )
    .map_err(|error| {
        Error::hinted(
            format!("failed to open psf image {}: {error}", path.display()),
            "pass a readable single-channel psf volume or a psf toml file to --psf",
        )
        .coded(crate::Code::Input)
    })?;
    let pyramid = image.pyramid();
    if pyramid.channel_count() == 0 || pyramid.level_count() == 0 {
        return Err(Error::hinted(
            format!("psf image {} holds no voxels", path.display()),
            "pass a non-empty psf volume",
        )
        .coded(crate::Code::Input));
    }
    let extent = pyramid.level(0).extent();
    let dims = [extent.x(), extent.y(), extent.z()];
    let ranges = [0..dims[0], 0..dims[1], 0..dims[2]];
    let data = image
        .read_region(0, 0, 0, &ranges, &grana_warp::Warp::IDENTITY)
        .map_err(|error| {
            Error::hinted(
                format!("failed to read psf image {}: {error}", path.display()),
                "pass a readable single-channel psf volume",
            )
            .coded(crate::Code::Input)
        })?;
    let mut values = (0..data.voxel_count())
        .map(|i| data.value(i))
        .collect::<Vec<f32>>();
    if dims.iter().any(|&d| d < 3) {
        return Err(Error::hinted(
            format!(
                "psf image {} measures {}x{}x{}, smaller than 3x3x3",
                path.display(),
                dims[0],
                dims[1],
                dims[2]
            ),
            "pass a three-dimensional psf volume",
        )
        .coded(crate::Code::Input));
    }
    let (nx, ny, nz) = (dims[0] as usize, dims[1] as usize, dims[2] as usize);
    let idx = |x: usize, y: usize, z: usize| x + nx * (y + ny * z);
    let low = values.iter().copied().fold(f32::INFINITY, f32::min);
    let mut sample = values.clone();
    let mid = sample.len() / 2;
    let median = {
        let (_, held, _) =
            sample.select_nth_unstable_by(mid, |left: &f32, right: &f32| left.total_cmp(right));
        *held
    };
    let span = median - low;
    let mut background = low;
    if span.is_finite() && span > 0.0 {
        const MODE_BINS: usize = 256;
        let mut counts = vec![0usize; MODE_BINS];
        for &value in &values {
            let scaled = ((value - low) / span) * MODE_BINS as f32;
            let slot = (scaled.floor() as usize).min(MODE_BINS - 1);
            counts[slot] += 1;
        }
        let best = counts
            .iter()
            .enumerate()
            .max_by_key(|(_, count)| **count)
            .map_or(0, |(index, _)| index);
        background = low + (best as f32 + 0.5) * (span / MODE_BINS as f32);
    }
    for value in &mut values {
        let adjusted = *value - background;
        *value = if adjusted.is_finite() && adjusted > 0.0 {
            adjusted
        } else {
            0.0
        };
    }
    let best = values.iter().copied().fold(0.0f32, f32::max);
    if best <= 0.0 {
        return Err(Error::hinted(
            format!(
                "psf image {} has no signal above its background mode",
                path.display()
            ),
            "pass a psf volume with positive intensity above background",
        )
        .coded(crate::Code::Input));
    }
    let smoothed = box_smooth(&box_smooth(&values, dims, 1), dims, 1);
    let mut peak = [0usize; 3];
    let mut best_smooth = -1.0f32;
    for z in 0..nz {
        for y in 0..ny {
            for x in 0..nx {
                let v = smoothed[idx(x, y, z)];
                if v > best_smooth {
                    best_smooth = v;
                    peak = [x, y, z];
                }
            }
        }
    }
    let mut centered = vec![0.0f32; values.len()];
    let center = [nx / 2, ny / 2, nz / 2];
    for z in 0..nz {
        for y in 0..ny {
            for x in 0..nx {
                let sx = (x + nx - center[0] + peak[0]) % nx;
                let sy = (y + ny - center[1] + peak[1]) % ny;
                let sz = (z + nz - center[2] + peak[2]) % nz;
                centered[idx(x, y, z)] = values[idx(sx, sy, sz)];
            }
        }
    }
    let total: f32 = centered.iter().sum();
    let mut half = [0usize; 3];
    for axis in 0..3 {
        let n = dims[axis] as usize;
        let mut profile = vec![0.0f32; n];
        for z in 0..nz {
            for y in 0..ny {
                for x in 0..nx {
                    let coord = [x, y, z][axis];
                    profile[coord] += centered[idx(x, y, z)];
                }
            }
        }
        let max_half = ((n - 1) / 2).min(31);
        let mut chosen = max_half;
        let mut mass = profile[center[axis]];
        for h in 0..=max_half {
            if h > 0 {
                mass += profile[center[axis] - h] + profile[center[axis] + h];
            }
            if h >= 2 && mass >= total * 0.9995 {
                chosen = h;
                break;
            }
        }
        half[axis] = chosen;
    }
    let kd = [
        2 * half[0] as u32 + 1,
        2 * half[1] as u32 + 1,
        2 * half[2] as u32 + 1,
    ];
    let mut cropped = Vec::with_capacity((kd[0] * kd[1] * kd[2]) as usize);
    for z in 0..kd[2] as usize {
        for y in 0..kd[1] as usize {
            for x in 0..kd[0] as usize {
                let sx = center[0] + x - half[0];
                let sy = center[1] + y - half[1];
                let sz = center[2] + z - half[2];
                cropped.push(centered[idx(sx, sy, sz)]);
            }
        }
    }
    let kernel = grana_optics::Kernel::from_values(kd, cropped);
    let measured = if pyramid.calibration().measured() {
        grana_optics::MeasuredPsf::new(pyramid.level(0).spacing(), vec![kernel])
    } else {
        grana_optics::MeasuredPsf::on_voxel_grid(vec![kernel])
    };
    Ok(Psf::measured(measured))
}

fn assigned_channels(
    flag: &str,
    entries: &[String],
    selected: &[u32],
    default: Option<f32>,
) -> Result<BTreeMap<u32, f32>, Error> {
    if entries.is_empty()
        && let Some(value) = default
    {
        return Ok(selected.iter().map(|channel| (*channel, value)).collect());
    }
    let list = selected
        .iter()
        .map(u32::to_string)
        .collect::<Vec<_>>()
        .join(",");
    let mut mapped = BTreeMap::new();
    let mut bare = Vec::new();
    for entry in entries {
        let trimmed = entry.trim();
        if trimmed.is_empty() {
            return Err(Error::invalid_hint(
                format!("{flag} needs a value or CHANNEL=VALUE"),
                "pass a number or CHANNEL=VALUE",
            ));
        }
        match trimmed.split_once('=') {
            Some((left, right)) => {
                let channel = left.trim().parse::<u32>().map_err(|_| {
                    Error::invalid_hint(
                        format!("{flag} channel `{}` is not a zero-based id", left.trim()),
                        "map channels with CHANNEL=VALUE",
                    )
                })?;
                if !selected.contains(&channel) {
                    return Err(Error::invalid_hint(
                        format!("{flag} maps channel {channel}, not selected ({list})"),
                        "map selected channels or add it to --channel",
                    ));
                }
                let value = right.trim().parse::<f32>().map_err(|_| {
                    Error::invalid_hint(
                        format!("{flag} value `{}` is not a number", right.trim()),
                        "pass a finite number after CHANNEL=",
                    )
                })?;
                if !value.is_finite() {
                    return Err(Error::invalid_hint(
                        format!("{flag} value for channel {channel} is not finite"),
                        "pass a finite number after CHANNEL=",
                    ));
                }
                if mapped.insert(channel, value).is_some() {
                    return Err(Error::invalid_hint(
                        format!("{flag} maps channel {channel} twice"),
                        "map each channel once",
                    ));
                }
            }
            None => {
                let value = trimmed.parse::<f32>().map_err(|_| {
                    Error::invalid_hint(
                        format!("{flag} value `{trimmed}` is not a number"),
                        "pass a finite number or CHANNEL=VALUE",
                    )
                })?;
                if !value.is_finite() {
                    return Err(Error::invalid_hint(
                        format!("{flag} value `{trimmed}` is not finite"),
                        "pass a finite number or CHANNEL=VALUE",
                    ));
                }
                bare.push(value);
            }
        }
    }
    let unmapped = selected
        .iter()
        .copied()
        .filter(|channel| !mapped.contains_key(channel))
        .collect::<Vec<_>>();
    if bare.is_empty() {
        if let Some(channel) = unmapped.first() {
            return Err(Error::invalid_hint(
                format!("no {flag} mapped to channel {channel}"),
                "map every selected channel with CHANNEL=VALUE",
            ));
        }
        return Ok(mapped);
    }
    if unmapped.is_empty() {
        return Err(Error::invalid_hint(
            format!("{flag} gives {} unmapped value(s)", bare.len()),
            "map values only to selected channels or repeat them for every channel",
        ));
    }
    if bare.len() == 1 && selected.len() > 1 && mapped.is_empty() {
        return Err(Error::invalid_hint(
            format!(
                "{flag} gives one value for {} selected channels",
                selected.len()
            ),
            "map channels with CHANNEL=VALUE or repeat the option once per channel",
        ));
    }
    if bare.len() == 1 || bare.len() == unmapped.len() {
        if bare.len() == unmapped.len() {
            for (channel, value) in unmapped.into_iter().zip(bare) {
                mapped.insert(channel, value);
            }
        } else {
            let value = bare[0];
            for channel in unmapped {
                mapped.insert(channel, value);
            }
        }
        return Ok(mapped);
    }
    Err(Error::invalid_hint(
        format!(
            "{flag} gives {} values for {} unmapped channels",
            bare.len(),
            unmapped.len()
        ),
        "map channels with CHANNEL=VALUE or repeat the option once per channel",
    ))
}

fn short_source(tag: &str) -> String {
    for prefix in ["file:", "image:"] {
        if let Some(hash) = tag.strip_prefix(prefix) {
            return format!("{prefix}{}", &hash[..hash.len().min(16)]);
        }
    }
    tag.to_string()
}

pub(super) fn resolve(optics: &Optics<'_>, selected: &[u32]) -> Result<(Table, String), Error> {
    let mut entries = BTreeMap::new();
    let mut tags = BTreeMap::new();
    if !optics.psf.is_empty() {
        if !optics.na.is_empty()
            || !optics.wavelength.is_empty()
            || !optics.immersion.is_empty()
            || !optics.sample.is_empty()
            || !optics.depth.is_empty()
        {
            return Err(Error::invalid_hint(
                "pass either --psf or --na/--wavelength/--immersion/--sample/--depth, not both",
                "pass --psf <file>, or the theoretical optics flags",
            ));
        }
        let (bare, mapped) = parse_psf_entries(optics.psf)?;
        let selected_list = selected
            .iter()
            .map(u32::to_string)
            .collect::<Vec<_>>()
            .join(",");
        for channel in mapped.keys() {
            if !selected.contains(channel) {
                return Err(Error::invalid_hint(
                    format!("--psf maps channel {channel}, not selected ({selected_list})"),
                    "map selected channels or add it to --channel",
                ));
            }
        }
        let mut files: BTreeMap<PathBuf, (Psf, String)> = BTreeMap::new();
        for &channel in selected {
            let path = if let Some(path) = mapped.get(&channel) {
                path.clone()
            } else if let Some(path) = &bare {
                path.clone()
            } else {
                return Err(Error::invalid_hint(
                    format!("no psf mapped to channel {channel}"),
                    "pass --psf <file> or --psf CHANNEL=FILE for every selected channel",
                ));
            };
            if !files.contains_key(&path) {
                files.insert(path.clone(), read_psf(&path)?);
            }
            let (psf, tag) = files
                .get(&path)
                .expect("the point spread function was read into the cache");
            entries.insert(
                channel,
                Channel {
                    psf: psf.clone(),
                    params: None,
                    source: short_source(tag),
                },
            );
            tags.insert(channel, tag.clone());
        }
    } else {
        if optics.na.is_empty() || optics.wavelength.is_empty() {
            return Err(Error::invalid_hint(
                "pass --psf or both --na and --wavelength",
                "e.g. --na 1.4 --wavelength 0.52",
            ));
        }
        let na = assigned_channels("--na", optics.na, selected, None)?;
        let wavelength = assigned_channels("--wavelength", optics.wavelength, selected, None)?;
        let immersion = assigned_channels(
            "--immersion",
            optics.immersion,
            selected,
            Some(DEFAULT_IMMERSION),
        )?;
        let sample = assigned_channels("--sample", optics.sample, selected, Some(DEFAULT_SAMPLE))?;
        let depth = assigned_channels("--depth", optics.depth, selected, Some(DEFAULT_DEPTH))?;
        for &channel in selected {
            let aperture = na
                .get(&channel)
                .expect("every selected channel holds a numerical aperture");
            let emission = wavelength
                .get(&channel)
                .expect("every selected channel holds a wavelength");
            let immersion = immersion
                .get(&channel)
                .expect("every selected channel holds an immersion index");
            let sample = sample
                .get(&channel)
                .expect("every selected channel holds a sample index");
            let depth = depth
                .get(&channel)
                .expect("every selected channel holds a depth");
            let Some(params) =
                PsfParams::checked(*aperture, *emission, *immersion, *sample, *depth)
            else {
                return Err(Error::invalid_hint(
                    format!("optical parameters out of range for channel {channel}"),
                    "check --na, --wavelength, --immersion, --sample and --depth",
                ));
            };
            let tag = format!(
                "params:{}:{}:{}:{}:{}",
                aperture.to_bits(),
                emission.to_bits(),
                immersion.to_bits(),
                sample.to_bits(),
                depth.to_bits()
            );
            entries.insert(
                channel,
                Channel {
                    psf: Psf::theoretical(params),
                    params: Some(params),
                    source: "theory".to_string(),
                },
            );
            tags.insert(channel, tag);
        }
    }
    let key = selected
        .iter()
        .map(|channel| {
            let tag = tags
                .get(channel)
                .expect("every selected channel holds a point spread function");
            format!("{channel}={tag}")
        })
        .collect::<Vec<_>>()
        .join("|");
    Ok((entries, key))
}

fn box_smooth(values: &[f32], dims: [u32; 3], radius: usize) -> Vec<f32> {
    let (nx, ny, nz) = (dims[0] as usize, dims[1] as usize, dims[2] as usize);
    let mut out = vec![0.0f32; values.len()];
    let mut pass = vec![0.0f32; values.len()];
    for z in 0..nz {
        for y in 0..ny {
            for x in 0..nx {
                let mut sum = 0.0f32;
                for dx in 0..=(2 * radius) {
                    let xx = (x + dx).saturating_sub(radius).min(nx - 1);
                    sum += values[xx + nx * (y + ny * z)];
                }
                pass[x + nx * (y + ny * z)] = sum;
            }
        }
    }
    for z in 0..nz {
        for y in 0..ny {
            for x in 0..nx {
                let mut sum = 0.0f32;
                for dy in 0..=(2 * radius) {
                    let yy = (y + dy).saturating_sub(radius).min(ny - 1);
                    sum += pass[x + nx * (yy + ny * z)];
                }
                out[x + nx * (y + ny * z)] = sum;
            }
        }
    }
    for z in 0..nz {
        for y in 0..ny {
            for x in 0..nx {
                let mut sum = 0.0f32;
                for dz in 0..=(2 * radius) {
                    let zz = (z + dz).saturating_sub(radius).min(nz - 1);
                    sum += out[x + nx * (y + ny * zz)];
                }
                pass[x + nx * (y + ny * z)] = sum;
            }
        }
    }
    pass
}

#[cfg(test)]
mod tests {
    use super::*;

    fn strings(values: &[&str]) -> Vec<String> {
        values.iter().map(|value| (*value).to_string()).collect()
    }

    fn optics<'a>(
        na: &'a [String],
        wavelength: &'a [String],
        immersion: &'a [String],
        sample: &'a [String],
        depth: &'a [String],
    ) -> Optics<'a> {
        Optics {
            psf: &[],
            na,
            wavelength,
            immersion,
            sample,
            depth,
        }
    }

    #[test]
    fn assigns_per_channel_mapped_and_repeated_optics() {
        let mapped = assigned_channels(
            "--wavelength",
            &strings(&["0=0.52", "1=0.64"]),
            &[0, 1],
            None,
        )
        .unwrap();
        assert_eq!(mapped.get(&0), Some(&0.52));
        assert_eq!(mapped.get(&1), Some(&0.64));
        let repeated =
            assigned_channels("--wavelength", &strings(&["0.52", "0.64"]), &[0, 1], None).unwrap();
        assert_eq!(mapped, repeated);
        let mixed = assigned_channels("--wavelength", &strings(&["0=0.52", "0.64"]), &[0, 1], None)
            .unwrap();
        assert_eq!(mapped, mixed);
        let single = assigned_channels("--na", &strings(&["1.4"]), &[0], None).unwrap();
        assert_eq!(single.get(&0), Some(&1.4));
        let defaulted = assigned_channels("--depth", &[], &[0, 1], Some(0.0)).unwrap();
        assert_eq!(defaulted.get(&0), Some(&0.0));
        assert_eq!(defaulted.get(&1), Some(&0.0));
    }

    #[test]
    fn rejects_ambiguous_or_missing_channel_optics() {
        let error = assigned_channels("--na", &strings(&["1.4"]), &[0, 1], None)
            .unwrap_err()
            .to_string();
        assert!(error.contains("selected channels"), "{error}");
        let error = assigned_channels("--na", &strings(&["0=1.4"]), &[0, 1], None)
            .unwrap_err()
            .to_string();
        assert!(error.contains("channel 1"), "{error}");
        let error = assigned_channels(
            "--na",
            &strings(&["0=1.4", "1=1.4", "2=1.4"]),
            &[0, 1],
            None,
        )
        .unwrap_err()
        .to_string();
        assert!(error.contains("not selected"), "{error}");
        let error = assigned_channels("--na", &strings(&["0=1.4", "0=1.2"]), &[0], None)
            .unwrap_err()
            .to_string();
        assert!(error.contains("twice"), "{error}");
        let error = assigned_channels("--na", &strings(&["0=1.4", "1=1.2", "1.0"]), &[0, 1], None)
            .unwrap_err()
            .to_string();
        assert!(error.contains("unmapped"), "{error}");
    }

    #[test]
    fn maps_theoretical_optics_to_distinct_channel_psfs_and_fingerprints() {
        let na = strings(&["0=1.4", "1=1.4"]);
        let wavelength = strings(&["0=0.52", "1=0.64"]);
        let base = optics(&na, &wavelength, &[], &[], &[]);
        let (entries, key) = resolve(&base, &[0, 1]).unwrap();
        assert_eq!(entries.len(), 2);
        assert_ne!(entries[&0].psf.digest(), entries[&1].psf.digest());
        assert!(key.contains("0=params:"));
        assert!(key.contains("|1=params:"));
        let repeated_wavelength = strings(&["0.52", "0.64"]);
        let repeated_na = strings(&["1.4", "1.4"]);
        let repeated = optics(&repeated_na, &repeated_wavelength, &[], &[], &[]);
        let (other, other_key) = resolve(&repeated, &[0, 1]).unwrap();
        assert_eq!(entries[&0].psf, other[&0].psf);
        assert_eq!(entries[&1].psf, other[&1].psf);
        assert_eq!(key, other_key);
        let per_channel_immersion = strings(&["0=1.33", "1=1.47"]);
        let per_channel_sample = strings(&["0=1.33", "1=1.38"]);
        let per_channel_depth = strings(&["0=0", "1=12.5"]);
        let varied = optics(
            &na,
            &wavelength,
            &per_channel_immersion,
            &per_channel_sample,
            &per_channel_depth,
        );
        let (varied_entries, varied_key) = resolve(&varied, &[0, 1]).unwrap();
        assert_eq!(entries[&0].psf, varied_entries[&0].psf);
        assert_ne!(entries[&1].psf, varied_entries[&1].psf);
        assert_ne!(key, varied_key);
        let spacing = Spacing::new(0.1, 0.1, 1.0);
        let fields0 = varied_entries[&0].fields(0, spacing, 5);
        let fields1 = varied_entries[&1].fields(1, spacing, 5);
        let field = |fields: &[(&'static str, String)], key: &str| {
            fields
                .iter()
                .find(|(held, _)| *held == key)
                .map(|(_, value)| value.clone())
                .unwrap_or_default()
        };
        assert_eq!(field(&fields0, "ch"), "0");
        assert_eq!(field(&fields0, "imm"), "1.33");
        assert_eq!(field(&fields1, "imm"), "1.47");
        assert_eq!(field(&fields1, "smp"), "1.38");
        assert_eq!(field(&fields1, "depth"), "12.5");
        assert_eq!(field(&fields0, "layers"), "1");
        let invalid = strings(&["0=1.4", "1=9.0"]);
        let bad = optics(&invalid, &wavelength, &[], &[], &[]);
        let error = resolve(&bad, &[0, 1]).unwrap_err().to_string();
        assert!(error.contains("channel 1"), "{error}");
    }

    #[test]
    fn rejects_mixing_psf_files_with_theoretical_optics() {
        let wave = strings(&["0.52"]);
        let mixed = Optics {
            psf: &strings(&["p.toml"]),
            na: &[],
            wavelength: &wave,
            immersion: &[],
            sample: &[],
            depth: &[],
        };
        let error = resolve(&mixed, &[0]).unwrap_err();
        assert!(matches!(error, Error::Invalid { .. }));
        assert!(error.to_string().contains("not both"));
    }
}
