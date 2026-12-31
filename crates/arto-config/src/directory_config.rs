use super::behavior::StartupBehavior;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// Where the file tree is rooted when the app starts.
///
/// There is no `onNewWindow` here: which folders a new window starts with is
/// decided by the command that opened it — Cmd+N carries the places alone,
/// Cmd+Shift+N duplicates this window's temporary roots as well — rather
/// than by a setting that has to guess between them.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct DirectoryConfig {
    /// The folder the first window works in, beside the places, or `null` for
    /// the places alone. A leading `~` stands for the home directory, so one
    /// `config.json` names the same folder on every machine.
    pub default_directory: Option<PathBuf>,
    /// Behavior on app startup: "default" or "last_closed"
    pub on_startup: StartupBehavior,
}

#[cfg(test)]
mod tests {
    use super::*;
    use indoc::indoc;

    #[test]
    fn a_default_directory_under_tilde_is_saved_as_written() {
        let json = indoc! {r#"
            {
              "defaultDirectory": "~/Documents/Arto",
              "onStartup": "default"
            }
        "#};
        let config: DirectoryConfig = serde_json::from_str(json).unwrap();
        assert_eq!(
            config.default_directory,
            Some(PathBuf::from("~/Documents/Arto"))
        );
        let saved = serde_json::to_string_pretty(&config).unwrap();
        assert_eq!(saved.trim(), json.trim());
    }
}
