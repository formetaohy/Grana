pub fn reference_wasm() -> &'static [u8] {
    include_bytes!(env!("GRANA_REFERENCE_PLUGIN_WASM"))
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
    }
}
