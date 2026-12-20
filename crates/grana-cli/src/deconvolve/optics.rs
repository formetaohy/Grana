use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use grana_optics::{Psf, PsfParams};

use crate::Error;

pub(super) type PsfTable = BTreeMap<u32, (Psf, String)>;

pub(super) struct Optics<'a> {
    pub psf: &'a [String],
    pub na: &'a [String],
    pub wavelength: &'a [String],
    pub immersion: f32,
    pub sample: f32,
    pub depth: f32,
}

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
                    "pass --psf CHANNEL=FILE with a toml psf path",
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
    let bytes = std::fs::read(path).map_err(|error| {
        Error::failed(format!(
            "failed to read the point spread function {}: {error}",
            path.display()
        ))
    })?;
    let psf = Psf::read_file(path).map_err(|detail| {
        Error::failed(format!(
            "failed to read the point spread function {}: {detail}",
            path.display()
        ))
    })?;
    Ok((
        psf,
        format!("file:{}", hex(&grana_file::sha256_bytes(&bytes))),
    ))
}

fn assigned_channels(
    flag: &str,
    entries: &[String],
    selected: &[u32],
) -> Result<BTreeMap<u32, f32>, Error> {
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

pub(super) fn resolve(optics: &Optics<'_>, selected: &[u32]) -> Result<(PsfTable, String), Error> {
    let mut entries = BTreeMap::new();
    if !optics.psf.is_empty() {
        if !optics.na.is_empty() || !optics.wavelength.is_empty() {
            return Err(Error::invalid_hint(
                "pass either --psf or --na/--wavelength, not both",
                "pass --psf <file>, or --na and --wavelength",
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
            let held = files
                .get(&path)
                .expect("the point spread function was read into the cache");
            entries.insert(channel, held.clone());
        }
    } else {
        if optics.na.is_empty() || optics.wavelength.is_empty() {
            return Err(Error::invalid_hint(
                "pass --psf or both --na and --wavelength",
                "e.g. --na 1.4 --wavelength 0.52",
            ));
        }
        let na = assigned_channels("--na", optics.na, selected)?;
        let wavelength = assigned_channels("--wavelength", optics.wavelength, selected)?;
        for &channel in selected {
            let aperture = na
                .get(&channel)
                .expect("every selected channel holds a numerical aperture");
            let emission = wavelength
                .get(&channel)
                .expect("every selected channel holds a wavelength");
            let Some(params) = PsfParams::checked(
                *aperture,
                *emission,
                optics.immersion,
                optics.sample,
                optics.depth,
            ) else {
                return Err(Error::invalid_hint(
                    format!("optical parameters out of range for channel {channel}"),
                    "check --na, --wavelength, --immersion, --sample and --depth",
                ));
            };
            let key = format!(
                "params:{}:{}:{}:{}:{}",
                aperture.to_bits(),
                emission.to_bits(),
                optics.immersion.to_bits(),
                optics.sample.to_bits(),
                optics.depth.to_bits()
            );
            entries.insert(channel, (Psf::theoretical(params), key));
        }
    }
    let key = selected
        .iter()
        .map(|channel| {
            let held = entries
                .get(channel)
                .expect("every selected channel holds a point spread function");
            format!("{channel}={}", held.1)
        })
        .collect::<Vec<_>>()
        .join("|");
    Ok((entries, key))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn strings(values: &[&str]) -> Vec<String> {
        values.iter().map(|value| (*value).to_string()).collect()
    }

    #[test]
    fn assigns_per_channel_mapped_and_repeated_optics() {
        let mapped =
            assigned_channels("--wavelength", &strings(&["0=0.52", "1=0.64"]), &[0, 1]).unwrap();
        assert_eq!(mapped.get(&0), Some(&0.52));
        assert_eq!(mapped.get(&1), Some(&0.64));
        let repeated =
            assigned_channels("--wavelength", &strings(&["0.52", "0.64"]), &[0, 1]).unwrap();
        assert_eq!(mapped, repeated);
        let mixed =
            assigned_channels("--wavelength", &strings(&["0=0.52", "0.64"]), &[0, 1]).unwrap();
        assert_eq!(mapped, mixed);
        let single = assigned_channels("--na", &strings(&["1.4"]), &[0]).unwrap();
        assert_eq!(single.get(&0), Some(&1.4));
    }

    #[test]
    fn rejects_ambiguous_or_missing_channel_optics() {
        let error = assigned_channels("--na", &strings(&["1.4"]), &[0, 1])
            .unwrap_err()
            .to_string();
        assert!(error.contains("selected channels"), "{error}");
        let error = assigned_channels("--na", &strings(&["0=1.4"]), &[0, 1])
            .unwrap_err()
            .to_string();
        assert!(error.contains("channel 1"), "{error}");
        let error = assigned_channels("--na", &strings(&["0=1.4", "1=1.4", "2=1.4"]), &[0, 1])
            .unwrap_err()
            .to_string();
        assert!(error.contains("not selected"), "{error}");
        let error = assigned_channels("--na", &strings(&["0=1.4", "0=1.2"]), &[0])
            .unwrap_err()
            .to_string();
        assert!(error.contains("twice"), "{error}");
        let error = assigned_channels("--na", &strings(&["0=1.4", "1=1.2", "1.0"]), &[0, 1])
            .unwrap_err()
            .to_string();
        assert!(error.contains("unmapped"), "{error}");
    }

    #[test]
    fn maps_theoretical_optics_to_distinct_channel_psfs_and_fingerprints() {
        let na = strings(&["0=1.4", "1=1.4"]);
        let wavelength = strings(&["0=0.52", "1=0.64"]);
        let optics = Optics {
            psf: &[],
            na: &na,
            wavelength: &wavelength,
            immersion: 1.33,
            sample: 1.33,
            depth: 0.0,
        };
        let (entries, key) = resolve(&optics, &[0, 1]).unwrap();
        assert_eq!(entries.len(), 2);
        assert_ne!(entries[&0].0.digest(), entries[&1].0.digest());
        assert_ne!(entries[&0].1, entries[&1].1);
        assert!(key.contains("0=params:"));
        assert!(key.contains("|1=params:"));
        let repeated_wavelength = strings(&["0.52", "0.64"]);
        let repeated_na = strings(&["1.4", "1.4"]);
        let repeated = Optics {
            psf: &[],
            na: &repeated_na,
            wavelength: &repeated_wavelength,
            immersion: 1.33,
            sample: 1.33,
            depth: 0.0,
        };
        let (other, other_key) = resolve(&repeated, &[0, 1]).unwrap();
        assert_eq!(entries, other);
        assert_eq!(key, other_key);
        let invalid = strings(&["0=1.4", "1=9.0"]);
        let bad = Optics {
            na: &invalid,
            ..optics
        };
        let error = resolve(&bad, &[0, 1]).unwrap_err().to_string();
        assert!(error.contains("channel 1"), "{error}");
    }

    #[test]
    fn rejects_mixing_psf_files_with_theoretical_optics() {
        let wave = strings(&["0.52"]);
        let optics = Optics {
            psf: &strings(&["p.toml"]),
            na: &[],
            wavelength: &wave,
            immersion: 1.33,
            sample: 1.33,
            depth: 0.0,
        };
        let error = resolve(&optics, &[0]).unwrap_err();
        assert!(matches!(error, Error::Invalid { .. }));
        assert!(error.to_string().contains("not both"));
    }
}
