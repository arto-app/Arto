//! Settings shared by every Built-in lens.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// How the models of the Built-in lenses are run.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default)]
pub struct BuiltinConfig {
    /// Where the engine runs the models: `auto` lets it use the GPU it finds
    /// and falls back to the processor when the GPU fails; `cpu` keeps the
    /// models on the processor from the start.
    pub device: BuiltinDevice,
}

/// The processor the engine of the Built-in lenses runs on.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum BuiltinDevice {
    #[default]
    Auto,
    Cpu,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_device_is_automatic_unless_the_configuration_says_cpu() {
        let parsed: BuiltinConfig = serde_json::from_str("{}").unwrap();
        assert_eq!(parsed.device, BuiltinDevice::Auto);
        let parsed: BuiltinConfig = serde_json::from_str(r#"{"device": "cpu"}"#).unwrap();
        assert_eq!(parsed.device, BuiltinDevice::Cpu);
        assert_eq!(
            serde_json::to_string(&BuiltinConfig::default()).unwrap(),
            r#"{"device":"auto"}"#
        );
    }
}
