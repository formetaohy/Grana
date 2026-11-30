use grana_object::{CellParams, FilamentParams, SpotParams, SurfaceFilter, SurfaceParams};
use grana_volume::Reach;

fn check<T: Clone>(
    params: T,
    count: usize,
    field: impl Fn(&T, usize) -> f32,
    set: impl Fn(&mut T, usize, f32),
    expected: &[f32],
) {
    assert_eq!(
        count,
        expected.len(),
        "the field count covers every parameter"
    );
    let held = (0..count)
        .map(|index| field(&params, index))
        .collect::<Vec<_>>();
    assert_eq!(
        held, expected,
        "the field order names every stored parameter"
    );
    for index in 0..count {
        let value = expected[index] + 0.125;
        let mut probe = params.clone();
        set(&mut probe, index, value);
        for (other, held) in expected.iter().enumerate() {
            let wanted = if other == index { value } else { *held };
            assert_eq!(
                field(&probe, other),
                wanted,
                "the field {index} writes only its own parameter"
            );
        }
    }
}

#[test]
fn every_field_writes_one_stored_parameter() {
    check(
        SpotParams::new(Reach::of([1.0, 2.0, 3.0]), 0.25),
        SpotParams::FIELD_COUNT,
        |params, index| params.field(index),
        |params, index, value| params.set_field(index, value),
        &[1.0, 2.0, 3.0, 0.25],
    );
    check(
        SurfaceParams::new(
            0.25,
            Reach::of([1.0, 2.0, 3.0]),
            0.5,
            0.75,
            SurfaceFilter::new(0.125, 0.25, 0.375, 0.5),
        ),
        SurfaceParams::FIELD_COUNT,
        |params, index| params.field(index),
        |params, index, value| params.set_field(index, value),
        &[0.25, 1.0, 2.0, 3.0, 0.5, 0.75, 0.125, 0.25, 0.375, 0.5],
    );
    check(
        CellParams::new(0.25, Reach::of([1.0, 2.0, 3.0])),
        CellParams::FIELD_COUNT,
        |params, index| params.field(index),
        |params, index, value| params.set_field(index, value),
        &[0.25, 1.0, 2.0, 3.0],
    );
    check(
        FilamentParams::new(0.25, 0.75),
        FilamentParams::FIELD_COUNT,
        |params, index| params.field(index),
        |params, index, value| params.set_field(index, value),
        &[0.25, 0.75],
    );
}
