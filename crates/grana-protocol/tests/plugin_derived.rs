use grana_plugin_api::Digest;
use grana_protocol::DerivedSpec;

fn document(params: &str, plugin: &str) -> String {
    format!(
        "kind = \"plugin\"\nchannel = \"raw\"\nname = \"plug\"\ntint = [1.0, 0.0, 0.0]\nintensity = [0.0, 255.0]\nplugin = \"{plugin}\"\nsha256 = \"{}\"\nparams = [{params}]\n",
        Digest::of(b"reference plugin")
    )
}

#[test]
fn a_plugin_derived_channel_round_trips_through_toml() {
    let parsed: DerivedSpec =
        toml::from_str(&document("2.0, 1.0", "reference")).expect("the plugin spec parses");
    assert!(parsed.checked().is_ok(), "the parsed spec validates");
    let text = toml::to_string(&parsed).expect("the plugin spec serializes");
    assert!(text.contains("kind = \"plugin\""), "{text}");
    let again: DerivedSpec = toml::from_str(&text).expect("the plugin spec re-parses");
    assert_eq!(again, parsed);
}

#[test]
fn a_plugin_derived_channel_refuses_non_finite_parameters() {
    let parsed: DerivedSpec =
        toml::from_str(&document("nan", "reference")).expect("the plugin spec parses");
    assert!(
        parsed.checked().is_err(),
        "a non-finite plugin parameter fails validation"
    );
}

#[test]
fn a_plugin_derived_channel_refuses_an_unnamed_plugin() {
    let parsed: DerivedSpec =
        toml::from_str(&document("2.0", " ")).expect("the plugin spec parses");
    assert!(
        parsed.checked().is_err(),
        "a plugin channel names the plugin it calls"
    );
}
