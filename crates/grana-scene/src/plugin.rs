use grana_base::fault::Fault;
use grana_plugin_api::{Capability, Pinned};

#[derive(Clone, Debug)]
pub struct PluginUse {
    role: &'static str,
    owner: String,
    pinned: Pinned,
    capability: Capability,
    params: Vec<f32>,
}

impl PluginUse {
    pub fn new(
        role: &'static str,
        owner: impl Into<String>,
        pinned: Pinned,
        capability: Capability,
        params: Vec<f32>,
    ) -> Self {
        Self {
            role,
            owner: owner.into(),
            pinned,
            capability,
            params,
        }
    }

    pub fn role(&self) -> &'static str {
        self.role
    }

    pub fn owner(&self) -> &str {
        &self.owner
    }

    pub fn pinned(&self) -> &Pinned {
        &self.pinned
    }

    pub fn capability(&self) -> Capability {
        self.capability
    }

    pub fn check(&self) -> Result<(), Fault> {
        grana_plugin_api::resolve(&self.pinned, self.capability, &self.params)
            .map(|_| ())
            .map_err(|failure| {
                Fault::external(format!(
                    "the plugin {} used by {} \"{}\" cannot run: {failure}",
                    self.pinned.name(),
                    self.role,
                    self.owner
                ))
            })
    }
}

pub fn check_plugins(uses: &[PluginUse]) -> Result<(), Fault> {
    for held in uses {
        held.check()?;
    }
    Ok(())
}
