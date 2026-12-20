use grana_volume::{Level, Orientation};
use serde_json::{Map, Value, json};

const VERSION_DIRECT: &str = "0.5";
const VERSION_NAMED: &str = "0.6";
pub(crate) const INTRINSIC: &str = "physical";
const DISPLAY: &str = "stage";

const ALIGNMENT_TOLERANCE: f64 = 1.0e-6;

const PERMUTATION: [[f64; 3]; 3] = [[0.0, 0.0, 1.0], [0.0, 1.0, 0.0], [1.0, 0.0, 0.0]];

const PLANE_PERMUTATION: [[f64; 3]; 3] = [[0.0, 1.0, 0.0], [1.0, 0.0, 0.0], [0.0, 0.0, 0.0]];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Schema {
    Direct,
    Named,
}

impl Schema {
    pub(crate) fn of(minor: u32) -> Self {
        if minor >= 6 {
            Self::Named
        } else {
            Self::Direct
        }
    }

    pub(crate) fn placed(_rotated: bool) -> Self {
        Self::Named
    }

    pub(crate) fn version(self) -> &'static str {
        match self {
            Self::Direct => VERSION_DIRECT,
            Self::Named => VERSION_NAMED,
        }
    }
}

pub(crate) fn axes(measured: bool, orientations: [Option<Orientation>; 3]) -> Vec<Value> {
    vec![
        json!({ "name": "t", "type": "time", "unit": "second", "discrete": false }),
        json!({ "name": "c", "type": "channel", "discrete": true }),
        space("z", measured, orientations[2]),
        space("y", measured, orientations[1]),
        space("x", measured, orientations[0]),
    ]
}

fn space(name: &str, measured: bool, orientation: Option<Orientation>) -> Value {
    let mut axis = Map::new();
    axis.insert("name".to_string(), Value::String(name.to_string()));
    axis.insert("type".to_string(), Value::String("space".to_string()));
    if measured {
        axis.insert("unit".to_string(), Value::String("micrometer".to_string()));
    }
    axis.insert("discrete".to_string(), Value::Bool(false));
    if let Some(orientation) = orientation {
        axis.insert(
            "orientation".to_string(),
            json!({ "type": "anatomical", "value": orientation.name() }),
        );
    }
    Value::Object(axis)
}

pub(crate) fn display_axes(
    spatial: usize,
    measured: bool,
    orientations: [Option<Orientation>; 3],
) -> Vec<Value> {
    ["x", "y", "z"][..spatial]
        .iter()
        .enumerate()
        .map(|(component, name)| space(name, measured, orientations[component]))
        .collect()
}

pub(crate) fn placement(level: Level, spatial: usize) -> [[f64; 3]; 3] {
    let basis = level.basis();
    let mut steps = [[0.0f64; 3]; 3];
    for (axis, step) in steps.iter_mut().enumerate() {
        let column = basis.column(axis);
        let length = column
            .iter()
            .map(|value| f64::from(*value) * f64::from(*value))
            .sum::<f64>()
            .sqrt();
        *step = column.map(|value| f64::from(value) / length);
    }
    let mut matrix = [[0.0; 3]; 3];
    for row in 0..spatial {
        for column in 0..spatial {
            matrix[row][column] = steps[spatial - 1 - column][row];
        }
    }
    matrix
}

pub(crate) fn oriented(
    orientations: [Option<Orientation>; 3],
    matrix: [[f64; 3]; 3],
    spatial: usize,
) -> [Option<Orientation>; 3] {
    const TOLERANCE: f64 = 1.0e-4;
    let mut output = [None; 3];
    for row in 0..spatial {
        let mut found = None;
        let mut aligned = true;
        for (column, &value) in matrix[row].iter().enumerate().take(spatial) {
            if value.abs() > 1.0 - TOLERANCE {
                if found.is_some() {
                    aligned = false;
                    break;
                }
                found = Some((column, value.signum()));
            } else if value.abs() > TOLERANCE {
                aligned = false;
                break;
            }
        }
        if !aligned {
            continue;
        }
        let Some((column, sign)) = found else {
            continue;
        };
        let input = spatial - 1 - column;
        output[row] = orientations[input].map(|orientation| {
            if sign > 0.0 {
                orientation
            } else {
                orientation.reversed()
            }
        });
    }
    output
}

pub(crate) fn rotated(level: Level, spatial: usize) -> bool {
    let matrix = placement(level, spatial);
    let reference = match spatial {
        2 => PLANE_PERMUTATION,
        _ => PERMUTATION,
    };
    (0..spatial).any(|row| {
        (0..spatial).any(|column| {
            (matrix[row][column] - reference[row][column]).abs() > ALIGNMENT_TOLERANCE
        })
    })
}

fn orthonormal(matrix: [[f64; 3]; 3], spatial: usize) -> bool {
    (0..spatial).all(|left| {
        (0..spatial).all(|right| {
            let dot = (0..spatial)
                .map(|row| matrix[row][left] * matrix[row][right])
                .sum::<f64>();
            let expected = f64::from(u8::from(left == right));
            (dot - expected).abs() <= ALIGNMENT_TOLERANCE
        })
    })
}

pub(crate) fn inverse(matrix: [[f64; 3]; 3]) -> [[f64; 3]; 3] {
    let column = |axis: usize| [matrix[0][axis], matrix[1][axis], matrix[2][axis]];
    let cross = |left: [f64; 3], right: [f64; 3]| {
        [
            left[1] * right[2] - left[2] * right[1],
            left[2] * right[0] - left[0] * right[2],
            left[0] * right[1] - left[1] * right[0],
        ]
    };
    let first = column(0);
    let second = column(1);
    let third = column(2);
    let normal = cross(second, third);
    let determinant = first[0] * normal[0] + first[1] * normal[1] + first[2] * normal[2];
    assert!(determinant.abs() > 1.0e-12, "an exported placement inverts");
    [
        cross(second, third),
        cross(third, first),
        cross(first, second),
    ]
    .map(|row| row.map(|value| value / determinant))
}

pub(crate) struct Display {
    pub(crate) matrix: [[f64; 3]; 3],
    pub(crate) dropped: Vec<usize>,
    pub(crate) spatial: usize,
    pub(crate) measured: bool,
    pub(crate) orientations: [Option<Orientation>; 3],
}

pub(crate) fn multiscales(
    schema: Schema,
    name: &str,
    axes: &[Value],
    datasets: Vec<Value>,
    display: Option<Display>,
) -> Value {
    if schema == Schema::Direct {
        assert!(
            display.is_none(),
            "the direct schema declares no display coordinate system"
        );
        return json!([{ "name": name, "axes": axes, "datasets": datasets }]);
    }
    let Some(display) = display else {
        return json!([{
            "name": name,
            "coordinateSystems": [{ "name": INTRINSIC, "axes": axes }],
            "datasets": datasets,
        }]);
    };
    let Display {
        matrix,
        dropped,
        spatial,
        measured,
        orientations,
    } = display;
    json!([{
        "name": name,
        "coordinateSystems": [
            { "name": INTRINSIC, "axes": axes },
            { "name": DISPLAY, "axes": display_axes(spatial, measured, orientations) },
        ],
        "datasets": datasets,
        "coordinateTransformations": [{
            "type": "sequence",
            "input": { "name": INTRINSIC },
            "output": { "name": DISPLAY },
            "transformations": [
                { "type": "projectAxis", "droppedInputs": dropped, "createdOutputs": [] },
                spatial_transform(matrix, spatial),
            ],
        }],
    }])
}

pub(crate) fn spatial_transform(matrix: [[f64; 3]; 3], spatial: usize) -> Value {
    if orthonormal(matrix, spatial) && determinant(&matrix, spatial) > 0.0 {
        json!({
            "type": "rotation",
            "rotation": (0..spatial)
                .map(|row| (0..spatial).map(|column| matrix[row][column]).collect::<Vec<_>>())
                .collect::<Vec<_>>(),
        })
    } else {
        let rows = (0..spatial)
            .map(|row| {
                (0..spatial)
                    .map(|column| matrix[row][column])
                    .chain(std::iter::once(0.0))
                    .collect::<Vec<_>>()
            })
            .collect::<Vec<_>>();
        json!({ "type": "affine", "affine": rows })
    }
}

pub(crate) fn placed_transform(matrix: [[f64; 3]; 3], offset: [f64; 3]) -> Value {
    if offset == [0.0; 3] {
        return spatial_transform(matrix, 3);
    }
    let rows = (0..3)
        .map(|row| {
            (0..3)
                .map(|column| matrix[row][column])
                .chain(std::iter::once(offset[row]))
                .collect::<Vec<_>>()
        })
        .collect::<Vec<_>>();
    json!({ "type": "affine", "affine": rows })
}

fn determinant(columns: &[[f64; 3]; 3], spatial: usize) -> f64 {
    if spatial == 2 {
        return columns[0][0] * columns[1][1] - columns[0][1] * columns[1][0];
    }
    let [x, y, z] = columns;
    x[0] * (y[1] * z[2] - y[2] * z[1]) - y[0] * (x[1] * z[2] - x[2] * z[1])
        + z[0] * (x[1] * y[2] - x[2] * y[1])
}

pub(crate) fn dataset(schema: Schema, path: &str, scale: &[f64], translation: &[f64]) -> Value {
    match schema {
        Schema::Direct => json!({
            "path": path,
            "coordinateTransformations": [
                { "type": "scale", "scale": scale },
                { "type": "translation", "translation": translation },
            ],
        }),
        Schema::Named => json!({
            "path": path,
            "coordinateTransformations": [{
                "type": "sequence",
                "input": { "path": path },
                "output": { "name": INTRINSIC },
                "transformations": [
                    { "type": "scale", "scale": scale },
                    { "type": "translation", "translation": translation },
                ],
            }],
        }),
    }
}
