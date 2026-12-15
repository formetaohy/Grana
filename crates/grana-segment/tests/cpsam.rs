use std::path::Path;

use grana_segment::{Segmenter, Settings};

fn header_of(bytes: &[u8]) -> (String, usize) {
    assert_eq!(&bytes[0..6], b"\x93NUMPY");
    if bytes[6] >= 2 {
        let length = u32::from_le_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]) as usize;
        (
            String::from_utf8_lossy(&bytes[12..12 + length]).into_owned(),
            12 + length,
        )
    } else {
        let length = u16::from_le_bytes([bytes[8], bytes[9]]) as usize;
        (
            String::from_utf8_lossy(&bytes[10..10 + length]).into_owned(),
            10 + length,
        )
    }
}

fn read_values(path: &str, kind: &str) -> (Vec<i64>, Vec<usize>) {
    let bytes = std::fs::read(path).expect("the reference reads");
    let (header, offset) = header_of(&bytes);
    assert!(header.contains(kind), "{header}");
    assert!(!header.contains("'fortran_order': True"), "{header}");
    let shape: Vec<usize> = header
        .split('(')
        .nth(1)
        .expect("a shape")
        .split(')')
        .next()
        .expect("a shape")
        .split(',')
        .filter_map(|part| part.trim().parse().ok())
        .collect();
    let values = bytes[offset..]
        .as_chunks::<4>()
        .0
        .iter()
        .map(|word| i32::from_le_bytes(*word) as i64)
        .collect();
    (values, shape)
}

fn read_f32(path: &str) -> Vec<f32> {
    let bytes = std::fs::read(path).expect("the reference input reads");
    let (header, offset) = header_of(&bytes);
    assert!(
        header.contains("'<f4'") || header.contains("\"<f4\""),
        "{header}"
    );
    bytes[offset..]
        .as_chunks::<4>()
        .0
        .iter()
        .map(|word| f32::from_le_bytes(*word))
        .collect()
}

#[test]
fn cpsam_segmentation_matches_the_upstream_masks() {
    let (Some(weights), Some(input), Some(masks)) = (
        std::env::var_os("GRANA_CPSAM_WEIGHTS"),
        std::env::var_os("GRANA_CPSAM_INPUT"),
        std::env::var_os("GRANA_CPSAM_MASKS"),
    ) else {
        return;
    };
    let values = read_f32(input.to_str().expect("a utf8 path"));
    assert_eq!(values.len(), 256 * 256);
    let (reference, shape) = read_values(masks.to_str().expect("a utf8 path"), "'<i4'");
    assert_eq!(shape, vec![256, 256]);
    let settings = Settings::new(0.5, 30.0, 0.0).expect("the settings hold");
    let graphics = grana_gpu::Headless::shared().expect("the headless graphics opens");
    let ledger = std::sync::Arc::clone(graphics.graphics().ledger());
    let segmenter =
        Segmenter::open(Path::new(&weights), settings, &ledger).expect("the pinned weights open");
    let plan = segmenter
        .plan(1 << 40)
        .expect("the plan fits the granted spare memory");
    let volume = segmenter
        .segment(
            grana_segment::VolumeInput {
                planes: &[values],
                width: 256,
                height: 256,
                spacing: [1.0, 1.0, 1.0],
            },
            plan,
            &grana_sync::Cancel::new(),
            &mut |_| {},
        )
        .expect("the plane segments");
    let labels = volume.labels();
    assert_eq!(labels.len(), reference.len());
    let count = labels.iter().copied().max().unwrap_or(0);
    let reference_count = reference.iter().copied().max().unwrap_or(0);
    let (mut both, mut either) = (0usize, 0usize);
    for (held, want) in labels.iter().zip(&reference) {
        match (*held > 0, *want > 0) {
            (true, true) => both += 1,
            (true, false) | (false, true) => either += 1,
            (false, false) => {}
        }
    }
    let overlap = both as f64 / (both + either) as f64;
    assert_eq!(
        i64::from(count),
        reference_count,
        "the same objects are found: red {count}, upstream {reference_count}"
    );
    assert!(
        overlap > 0.7,
        "the foreground tracks the upstream masks: overlap {overlap}"
    );
}
