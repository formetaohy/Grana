use grana_exec::Cancel;
use grana_restore::{JointGrid, JointView, Restorer};

fn gaussian_kernel() -> Vec<f32> {
    let half = 2.0f32;
    let mut values = Vec::with_capacity(125);
    for z in -2..=2 {
        for y in -2..=2 {
            for x in -2..=2 {
                let distance = (x * x + y * y + z * z) as f32 / (2.0 * half);
                values.push((-distance).exp());
            }
        }
    }
    let sum: f32 = values.iter().sum();
    values.iter().map(|value| value / sum).collect()
}

#[test]
fn a_single_identity_view_restores_on_the_device() {
    let Ok(restorer) = Restorer::graphics() else {
        return;
    };
    let side = 12usize;
    let mut measured = vec![0.05f32; side * side * side];
    for z in 0..side {
        for y in 0..side {
            for x in 0..side {
                let distance = ((x as f32 - 5.5).powi(2)
                    + (y as f32 - 5.5).powi(2)
                    + (z as f32 - 5.5).powi(2))
                .sqrt();
                measured[x + side * (y + side * z)] += (-distance / 1.5).exp();
            }
        }
    }
    let kernel = gaussian_kernel();
    let identity = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
    let view = JointView {
        dims: [side as u32; 3],
        spacing: [1.0, 1.0, 1.0],
        measured: &measured,
        kernel_dims: [5, 5, 5],
        kernel: &kernel,
        forward: identity,
        forward_offset: [0.0; 3],
        inverse: identity,
        inverse_offset: [0.0; 3],
    };
    let shared = JointGrid {
        dims: [side as u32; 3],
        spacing: [1.0, 1.0, 1.0],
        origin: [0.0; 3],
    };
    let restored = restorer
        .joint_restore(
            &shared,
            &measured,
            std::slice::from_ref(&view),
            5,
            0.0,
            &Cancel::default(),
        )
        .expect("the joint restoration runs");
    assert_eq!(restored.len(), measured.len());
    assert!(
        restored
            .iter()
            .all(|value| value.is_finite() && *value >= 0.0),
        "the joint restoration stays physical"
    );
    let moved = restored
        .iter()
        .zip(&measured)
        .map(|(held, before)| (held - before).abs())
        .fold(0.0f32, f32::max);
    assert!(
        moved > 1.0e-4,
        "the joint restoration changes the estimate: {moved}"
    );
}
