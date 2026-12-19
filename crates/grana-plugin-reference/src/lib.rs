pub fn reference_wasm() -> &'static [u8] {
    include_bytes!(env!("GRANA_REFERENCE_PLUGIN_WASM"))
}

fn parameter(name: &str, default: f32, minimum: f32, maximum: f32) -> grana_plugin_api::Parameter {
    grana_plugin_api::Parameter {
        name: name.to_string(),
        default,
        minimum,
        maximum,
    }
}

pub fn reference_manifest() -> grana_plugin_api::Manifest {
    grana_plugin_api::Manifest {
        name: "reference".to_string(),
        version: 1,
        wasm: "reference.wasm".to_string(),
        limits: grana_plugin_api::Limits {
            fuel: 1_000_000_000,
            memory_bytes: 1 << 28,
        },
        capabilities: grana_plugin_api::Capabilities {
            channel: true,
            transform: true,
            measure: true,
        },
        parameters: grana_plugin_api::Parameters {
            channel: vec![
                parameter("gain", 1.0, 0.0, 64.0),
                parameter("offset", 0.0, -64.0, 64.0),
            ],
            transform: vec![
                parameter("shift_x", 0.0, -1024.0, 1024.0),
                parameter("shift_y", 0.0, -1024.0, 1024.0),
                parameter("shift_z", 0.0, -1024.0, 1024.0),
                parameter("minimum_radius", 0.0, 0.0, 1024.0),
                parameter("scale", 1.0, 0.0, 64.0),
            ],
            measure: vec![
                parameter("volume_weight", 1.0, -64.0, 64.0),
                parameter("reach", 0.0, -64.0, 64.0),
            ],
        },
        digest: None,
    }
}
