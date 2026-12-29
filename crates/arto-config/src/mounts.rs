use arto_types::is_extension_id;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashSet;

/// A source of documents other than the disk — a knowledge base, a wiki —
/// shown in the panel and read through a driver: a program Arto starts and
/// asks for the source's documents.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Mount {
    /// Unique among the mounts, made of letters, digits, `-` and `_`. The
    /// history, the stars and the highlights name the source's documents by
    /// it, so changing it loses them.
    pub id: String,
    /// What the panel calls the source.
    pub label: String,
    /// The id of the extension that is the driver, as added in Preferences.
    /// Omit `command` when choosing one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub driver: Option<String>,
    /// The driver to start: the program, then its arguments. It is run as
    /// is, without a shell.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub command: Vec<String>,
    /// Handed to the driver untouched when it starts: which workspace,
    /// which channels. What it may hold is the driver's to say.
    #[serde(default, skip_serializing_if = "Value::is_null")]
    pub settings: Value,
}

/// A new source's stable identity, without taking one already in use.
pub fn unused_mount_id(mounts: &[Mount], base: &str) -> String {
    if !mounts.iter().any(|mount| mount.id == base) {
        return base.to_string();
    }
    (2..)
        .map(|n| format!("{base}-{n}"))
        .find(|id| !mounts.iter().any(|mount| mount.id == *id))
        .expect("a finite list cannot take every id")
}

/// Why a configured mount cannot be offered.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum MountError {
    #[error("a mount has an empty id")]
    EmptyId,
    #[error("mount {0:?} has an id with characters other than letters, digits, `-` and `_`")]
    InvalidId(String),
    #[error("mount {0:?} is defined more than once")]
    DuplicateId(String),
    #[error("mount {0:?} has no command to start its driver")]
    NoCommand(String),
    #[error("mount {0:?} names both an extension and a command")]
    DriverAndCommand(String),
    #[error("mount {0:?} names its driver by something that is not an extension's id")]
    InvalidDriver(String),
}

/// The mounts that can be offered, and what is wrong with the others.
///
/// A mount with a problem is left out on its own, so one mistake in the list
/// does not take the rest away. Every definition of a repeated id is left
/// out, since which one was meant cannot be told.
pub fn usable_mounts(mounts: &[Mount]) -> (Vec<&Mount>, Vec<MountError>) {
    let repeated = {
        let mut seen = HashSet::new();
        mounts
            .iter()
            .filter(|mount| !seen.insert(mount.id.as_str()))
            .map(|mount| mount.id.as_str())
            .collect::<HashSet<_>>()
    };
    let mut errors: Vec<MountError> = repeated
        .iter()
        .filter(|id| !id.is_empty())
        .map(|id| MountError::DuplicateId(id.to_string()))
        .collect();
    errors.sort_by_key(|error| error.to_string());
    let mut usable = Vec::new();
    for mount in mounts {
        if !mount.id.is_empty() && repeated.contains(mount.id.as_str()) {
            continue;
        }
        match own_problem(mount) {
            Some(error) => errors.push(error),
            None => usable.push(mount),
        }
    }
    (usable, errors)
}

fn own_problem(mount: &Mount) -> Option<MountError> {
    if mount.id.is_empty() {
        Some(MountError::EmptyId)
    } else if !mount
        .id
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        Some(MountError::InvalidId(mount.id.clone()))
    } else if mount.driver.is_some() && !mount.command.is_empty() {
        Some(MountError::DriverAndCommand(mount.id.clone()))
    } else if mount
        .driver
        .as_ref()
        .is_some_and(|driver| !is_extension_id(driver))
    {
        Some(MountError::InvalidDriver(mount.id.clone()))
    } else if mount.driver.is_none()
        && mount
            .command
            .first()
            .is_none_or(|program| program.is_empty())
    {
        Some(MountError::NoCommand(mount.id.clone()))
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use indoc::indoc;
    use serde_json::json;

    fn mount(id: &str) -> Mount {
        Mount {
            id: id.into(),
            label: id.to_uppercase(),
            driver: None,
            command: vec!["wiki-driver".into()],
            settings: Value::Null,
        }
    }

    #[test]
    fn a_mount_is_read_with_its_settings_untouched() {
        let json = indoc! {r#"
            {
              "id": "wiki",
              "label": "Wiki",
              "command": ["wiki-driver", "--stdio"],
              "settings": {"workspace": "acme", "channels": [1, 2]}
            }
        "#};

        let mount: Mount = serde_json::from_str(json).unwrap();

        assert_eq!(mount.command, ["wiki-driver", "--stdio"]);
        assert_eq!(
            mount.settings,
            json!({"workspace": "acme", "channels": [1, 2]})
        );
    }

    #[test]
    fn a_mount_without_settings_hands_the_driver_null() {
        let mount: Mount =
            serde_json::from_value(json!({"id": "w", "label": "W", "command": ["d"]})).unwrap();

        assert_eq!(mount.settings, Value::Null);
        assert_eq!(
            serde_json::to_value(&mount).unwrap(),
            json!({"id": "w", "label": "W", "command": ["d"]})
        );
    }

    #[test]
    fn well_formed_mounts_are_all_usable_in_order() {
        let mounts = [mount("wiki"), mount("kb_2"), mount("team-notes")];

        let (usable, errors) = usable_mounts(&mounts);

        assert_eq!(
            usable.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(),
            ["wiki", "kb_2", "team-notes"]
        );
        assert!(errors.is_empty());
    }

    #[test]
    fn a_mount_with_a_problem_is_left_out_alone() {
        let mounts = [
            mount(""),
            mount("has space"),
            mount("a/b"),
            Mount {
                command: vec![],
                ..mount("silent")
            },
            Mount {
                command: vec![String::new()],
                ..mount("blank")
            },
            mount("fine"),
        ];

        let (usable, errors) = usable_mounts(&mounts);

        assert_eq!(
            usable.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(),
            ["fine"]
        );
        assert_eq!(
            errors,
            [
                MountError::EmptyId,
                MountError::InvalidId("has space".into()),
                MountError::InvalidId("a/b".into()),
                MountError::NoCommand("silent".into()),
                MountError::NoCommand("blank".into()),
            ]
        );
    }

    #[test]
    fn every_definition_of_a_repeated_id_is_left_out() {
        let mounts = [mount("wiki"), mount("kb"), mount("wiki")];

        let (usable, errors) = usable_mounts(&mounts);

        assert_eq!(
            usable.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(),
            ["kb"]
        );
        assert_eq!(errors, [MountError::DuplicateId("wiki".into())]);
    }

    #[test]
    fn an_extension_needs_no_command() {
        let mount: Mount = serde_json::from_value(json!({
            "id": "slite", "label": "Team", "driver": "slite"
        }))
        .unwrap();
        assert_eq!(mount.driver, Some("slite".to_string()));
        assert!(mount.command.is_empty());
        assert!(usable_mounts(&[mount]).1.is_empty());
    }

    #[test]
    fn a_mount_cannot_name_both_an_extension_and_a_command() {
        let mut mount = mount("slite");
        mount.driver = Some("slite".to_string());
        assert_eq!(
            usable_mounts(&[mount]).1,
            [MountError::DriverAndCommand("slite".into())]
        );
    }

    #[test]
    fn a_mount_whose_driver_cannot_be_an_extension_is_left_out() {
        for driver in ["", "../slite", "Slite"] {
            let mut mount = mount("wiki");
            mount.command.clear();
            mount.driver = Some(driver.to_string());
            assert_eq!(
                usable_mounts(&[mount]).1,
                [MountError::InvalidDriver("wiki".into())]
            );
        }
    }

    #[test]
    fn adding_a_driver_does_not_reuse_an_existing_sources_identity() {
        let mounts = [mount("slite"), mount("slite-2"), mount("wiki")];
        assert_eq!(unused_mount_id(&mounts, "slite"), "slite-3");
        assert_eq!(unused_mount_id(&mounts, "source"), "source");
    }
}
