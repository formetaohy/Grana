use grana_base::fault::Fault;
use grana_plugin_api::{Capability, Pinned};
use grana_scene::PluginUse;

use crate::{DerivedSpec, Protocol, SourceSpec};

impl Protocol {
    pub fn plugin_uses(&self) -> Vec<PluginUse> {
        let mut uses = Vec::new();
        for derived in &self.derived {
            if let DerivedSpec::Plugin(spec) = derived {
                uses.push(PluginUse::new(
                    "channel",
                    spec.name.clone(),
                    Pinned::new(spec.plugin.clone(), spec.sha256),
                    Capability::Channel,
                    spec.params.clone(),
                ));
            }
        }
        for set in &self.sets {
            if let SourceSpec::Transformed {
                plugin,
                sha256,
                params,
                ..
            } = set.source()
            {
                uses.push(PluginUse::new(
                    "object set",
                    set.name.clone(),
                    Pinned::new(plugin.clone(), *sha256),
                    Capability::Transform,
                    params.clone(),
                ));
            }
            if let Some((pinned, params)) = set.measure().and_then(|measure| measure.plugin()) {
                uses.push(PluginUse::new(
                    "measure",
                    set.name.clone(),
                    pinned,
                    Capability::Measure,
                    params,
                ));
            }
        }
        uses
    }

    pub fn check_plugins(&self) -> Result<(), Fault> {
        grana_scene::check_plugins(&self.plugin_uses())
    }
}
