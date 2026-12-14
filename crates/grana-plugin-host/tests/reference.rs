use grana_plugin_api::{Digest, Failure, Pinned, Runtime};
use grana_plugin_host::{MeasureData, Registry, SpotData};
use grana_plugin_reference::{reference_manifest, reference_wasm};

fn registry() -> Registry {
    let mut registry = Registry::default();
    registry.register(reference_manifest(), reference_wasm().to_vec());
    registry
}

fn pinned(registry: &Registry) -> Pinned {
    Pinned::new(
        "reference",
        registry
            .digest("reference")
            .expect("the reference plugin loads"),
    )
}

#[test]
fn a_channel_plugin_maps_every_voxel() {
    let registry = registry();
    let pin = pinned(&registry);
    let values = [1.0f32, 2.0, 4.0];
    let mapped = registry
        .channel(&pin, &values, &[2.0, 1.0])
        .expect("the plugin maps the tile");
    assert_eq!(mapped, vec![3.0, 5.0, 9.0]);
}

#[test]
fn a_channel_plugin_carries_absent_voxels_through() {
    let registry = registry();
    let pin = pinned(&registry);
    let values = [f32::NAN, 2.0];
    let mapped = registry
        .channel(&pin, &values, &[2.0, 1.0])
        .expect("the plugin maps the tile");
    assert!(mapped[0].is_nan());
    assert_eq!(mapped[1], 5.0);
}

#[test]
fn a_channel_plugin_reports_its_refusal() {
    let registry = registry();
    let pin = pinned(&registry);
    let error = registry
        .channel(&pin, &[1.0], &[f32::NAN])
        .expect_err("the host refuses a non-finite gain");
    assert!(matches!(error, Failure::Refused(_)), "{error}");
    let error = registry
        .channel(&pin, &[1.0], &[65.0])
        .expect_err("the host refuses a gain beyond the declared range");
    assert!(matches!(error, Failure::Refused(_)), "{error}");
}

#[test]
fn a_channel_plugin_falls_back_to_its_declared_defaults() {
    let registry = registry();
    let pin = pinned(&registry);
    let mapped = registry
        .channel(&pin, &[1.0, 2.0], &[])
        .expect("the declared defaults fill the parameters");
    assert_eq!(mapped, vec![1.0, 2.0]);
    let entries = registry.entries();
    assert_eq!(entries.len(), 1);
    assert_eq!(
        entries[0].defaults(grana_plugin_api::Capability::Channel),
        vec![1.0, 0.0]
    );
    assert_eq!(
        entries[0].parameters(grana_plugin_api::Capability::Channel)[0].name,
        "gain"
    );
}

#[test]
fn a_plugin_without_the_channel_capability_is_refused() {
    let mut manifest = reference_manifest();
    manifest.capabilities.channel = false;
    let mut registry = Registry::default();
    registry.register(manifest, reference_wasm().to_vec());
    let pin = pinned(&registry);
    let error = registry
        .channel(&pin, &[1.0], &[1.0])
        .expect_err("the capability is required");
    assert!(matches!(error, Failure::Refused(_)), "{error}");
}

#[test]
fn a_plugin_that_runs_out_of_fuel_is_stopped() {
    let mut manifest = reference_manifest();
    manifest.limits.fuel = 1;
    let mut registry = Registry::default();
    registry.register(manifest, reference_wasm().to_vec());
    let pin = pinned(&registry);
    let error = registry
        .channel(&pin, &[1.0], &[1.0])
        .expect_err("the plugin exhausts its fuel");
    assert!(matches!(error, Failure::Stopped(_)), "{error}");
}

#[test]
fn a_transform_plugin_moves_scales_and_drops_spots() {
    let registry = registry();
    let pin = pinned(&registry);
    let plugin = registry.get(&pin).expect("the reference plugin resolves");
    let spots = [
        SpotData {
            id: 7,
            frame: 0,
            position: [1.0, 2.0, 3.0],
            radius: 2.0,
        },
        SpotData {
            id: 8,
            frame: 0,
            position: [0.0, 0.0, 0.0],
            radius: 0.5,
        },
    ];
    let moved = plugin
        .transform(&spots, &[10.0, 20.0, 30.0, 1.0, 2.0])
        .expect("the plugin transforms the spots");
    assert_eq!(moved.len(), 1);
    assert_eq!(moved[0].id, 7);
    assert_eq!(moved[0].position, [11.0, 22.0, 33.0]);
    assert_eq!(moved[0].radius, 4.0);
}

#[test]
fn a_measure_plugin_scores_every_row() {
    let registry = registry();
    let pin = pinned(&registry);
    let plugin = registry.get(&pin).expect("the reference plugin resolves");
    let rows = [
        MeasureData {
            id: 1,
            frame: 0,
            position: [1.0, 2.0, 3.0],
            volume: 4.0,
        },
        MeasureData {
            id: 2,
            frame: 1,
            position: [0.0, 0.0, 0.0],
            volume: 1.0,
        },
    ];
    let scored = plugin
        .measure(&rows, &[1.0, 0.5])
        .expect("the plugin measures the rows");
    assert_eq!(scored, vec![4.0 + 3.0, 1.0]);
}

#[test]
fn a_registered_plugin_resolves_by_its_pinned_digest() {
    let registry = registry();
    let digest = registry
        .digest("reference")
        .expect("the reference plugin loads");
    let pinned = Pinned::new("reference", digest);
    assert!(registry.get(&pinned).is_ok());

    let stale = Pinned::new("reference", Digest::of(b"another module"));
    let error = registry.get(&stale).err().expect("a stale pin is refused");
    assert!(
        error.to_string().contains("does not match the pinned"),
        "{error}"
    );

    let absent = Pinned::new("missing", digest);
    let error = registry
        .get(&absent)
        .err()
        .expect("an absent plugin is refused");
    assert!(
        error.to_string().contains("no plugin carries this name"),
        "{error}"
    );
}

#[test]
fn a_manifest_beside_its_module_loads() {
    let directory = std::env::temp_dir().join("grana-plugin-registry");
    let _ = std::fs::remove_dir_all(&directory);
    std::fs::create_dir_all(&directory).expect("the fixture directory exists");
    let manifest = reference_manifest();
    let bytes = reference_wasm();
    std::fs::write(directory.join("reference.wasm"), bytes).expect("the module writes");
    let text = toml::to_string(&manifest).expect("the manifest serializes");
    std::fs::write(directory.join("reference.plugin.toml"), text).expect("the manifest writes");

    let registry = Registry::load_dir(&directory).expect("the registry loads");
    assert_eq!(registry.names(), vec!["reference"]);
    let digest = registry
        .digest("reference")
        .expect("the plugin is registered");
    assert_eq!(digest, Digest::of(bytes));
    let _ = std::fs::remove_dir_all(&directory);
}
