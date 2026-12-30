use crate::Error;
use arto_types::is_extension_id;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// The versions of the manifest's format this reads. Version 1 describes a
/// driver and nothing else; version 2 says what kind of program it is.
const MANIFEST_VERSIONS: [u32; 2] = [1, 2];

/// What an extension says about itself: `arto-extension.json` in a release.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Manifest {
    pub manifest_version: u32,
    /// What the program is to Arto. A manifest that does not say is a
    /// driver's.
    #[serde(default)]
    pub kind: Kind,
    /// What a mount's `driver` names a driver by.
    pub id: String,
    pub name: String,
    pub version: String,
    #[serde(default)]
    pub description: String,
    /// The version of its kind's protocol it speaks.
    pub protocol_version: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub secret: Option<Secret>,
    /// Its program for each target it was built for, by target triple.
    pub executables: BTreeMap<String, Executable>,
}

/// What an extension's program does for Arto.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    /// Brings the documents of a mounted source in (see `arto-driver`).
    #[default]
    Driver,
    /// Runs the models of the Built-in lenses (see `arto-engine`).
    Engine,
}

impl Kind {
    /// The version of its protocol this Arto speaks.
    fn protocol_version(self) -> u32 {
        match self {
            Self::Driver => arto_driver::PROTOCOL_VERSION,
            Self::Engine => arto_engine::PROTOCOL_VERSION,
        }
    }
}

/// A secret the reader gives the extension, kept by Arto and handed over as
/// one of the settings.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Secret {
    /// The setting the extension reads it from.
    pub setting: String,
    pub label: Localized,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hint: Option<Localized>,
}

/// A text in the languages its author wrote it in, by language code.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Localized(BTreeMap<String, String>);

impl Localized {
    /// The text for `locale`, or in English when it has none.
    pub fn get(&self, locale: impl AsRef<str>) -> &str {
        let locale = locale.as_ref();
        let language = locale.split(['-', '_']).next().unwrap_or(locale);
        [locale, language, "en"]
            .iter()
            .find_map(|code| self.0.get(*code))
            .map(String::as_str)
            .unwrap_or_default()
    }
}

/// One program of a release.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Executable {
    /// The release asset that is the program itself.
    pub asset: String,
    pub sha256: String,
}

impl Manifest {
    pub fn parse(json: impl AsRef<[u8]>) -> Result<Self, Error> {
        /// The versions alone, since a format not known here may differ in
        /// everything else.
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Versions {
            manifest_version: u32,
        }
        let invalid = |error: serde_json::Error| Error::InvalidManifest(error.to_string());
        let json = json.as_ref();
        let versions: Versions = serde_json::from_slice(json).map_err(invalid)?;
        if !MANIFEST_VERSIONS.contains(&versions.manifest_version) {
            return Err(Error::Unsupported);
        }
        let manifest: Self = serde_json::from_slice(json).map_err(invalid)?;
        // Version 1 had no kind, and an Arto that reads only version 1 would
        // take any program for a driver: a manifest that wants to be read as
        // something else has to say so in a version those Artos refuse.
        if manifest.manifest_version == 1 && manifest.kind != Kind::Driver {
            return Err(Error::InvalidManifest("kind".to_string()));
        }
        if manifest.protocol_version != manifest.kind.protocol_version() {
            return Err(Error::Unsupported);
        }
        manifest.validate()?;
        Ok(manifest)
    }

    /// The program for the system Arto runs on.
    pub fn executable(&self) -> Result<&Executable, Error> {
        self.executables
            .get(&current_target())
            .ok_or(Error::NotForThisSystem)
    }

    fn validate(&self) -> Result<(), Error> {
        let require = |valid: bool, what: &str| {
            valid
                .then_some(())
                .ok_or_else(|| Error::InvalidManifest(what.to_string()))
        };
        require(is_extension_id(&self.id), "id")?;
        require(!self.name.trim().is_empty(), "name")?;
        require(is_text(&self.name, 100), "name")?;
        require(is_version(&self.version), "version")?;
        require(is_text(&self.description, 500), "description")?;
        require(self.kind == Kind::Driver || self.secret.is_none(), "secret")?;
        if let Some(secret) = &self.secret {
            require(is_setting(&secret.setting), "secret.setting")?;
            require(is_localized(&secret.label), "secret.label")?;
            require(secret.hint.as_ref().is_none_or(is_localized), "secret.hint")?;
        }
        for (target, executable) in &self.executables {
            require(
                is_asset_name(&executable.asset),
                &format!("executables.{target}.asset"),
            )?;
            require(
                executable.sha256.len() == 64
                    && executable
                        .sha256
                        .bytes()
                        .all(|byte| byte.is_ascii_hexdigit()),
                &format!("executables.{target}.sha256"),
            )?;
        }
        Ok(())
    }
}

/// The target triple extensions are built for that this system runs.
pub fn current_target() -> String {
    let system = match std::env::consts::OS {
        "macos" => "apple-darwin",
        "linux" => "unknown-linux-gnu",
        "windows" => "pc-windows-msvc",
        other => other,
    };
    format!("{}-{system}", std::env::consts::ARCH)
}

/// Text shown to the reader as the author wrote it: nothing in it can move
/// the text around it or write over it.
fn is_text(text: &str, max: usize) -> bool {
    text.chars().count() <= max
        && !text.chars().any(|c| {
            c.is_control() || matches!(c, '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
}

fn is_localized(text: &Localized) -> bool {
    text.0.get("en").is_some_and(|text| !text.trim().is_empty())
        && text.0.values().all(|text| is_text(text, 500))
}

fn is_version(version: &str) -> bool {
    is_name(version, 64, ".-+")
}

fn is_setting(setting: &str) -> bool {
    is_name(setting, 64, "_-")
}

/// Whether `name` stays one plain segment of a URL.
fn is_asset_name(name: &str) -> bool {
    is_name(name, 128, "-_.")
}

fn is_name(name: &str, max: usize, punctuation: &str) -> bool {
    name.len() <= max
        && name.starts_with(|c: char| c.is_ascii_alphanumeric())
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || punctuation.contains(c))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Value};

    fn slite() -> Value {
        json!({
            "manifestVersion": 1,
            "id": "slite",
            "name": "Slite",
            "version": "0.1.0",
            "description": "Read a Slite workspace in Arto",
            "protocolVersion": 1,
            "secret": {
                "setting": "apiKey",
                "label": {"en": "API key", "ja": "API キー"},
                "hint": {"en": "Create a key in Slite."}
            },
            "executables": {
                "aarch64-apple-darwin": {
                    "asset": "arto-driver-slite-aarch64-apple-darwin",
                    "sha256": "a".repeat(64)
                }
            }
        })
    }

    fn parse(json: &Value) -> Result<Manifest, Error> {
        Manifest::parse(json.to_string())
    }

    fn with(path: &str, value: Value) -> Value {
        let mut json = slite();
        *json.pointer_mut(path).unwrap() = value;
        json
    }

    #[test]
    fn a_manifest_says_what_the_extension_is_and_which_secret_it_needs() {
        let manifest = parse(&slite()).unwrap();
        assert_eq!(manifest.id, "slite");
        assert_eq!(manifest.version, "0.1.0");
        assert_eq!(manifest.secret.unwrap().setting, "apiKey");
    }

    #[test]
    fn a_manifest_may_leave_out_the_secret_and_add_what_arto_does_not_know() {
        let mut json = slite();
        json.as_object_mut().unwrap().remove("secret");
        json["homepage"] = json!("https://example.com");
        assert_eq!(parse(&json).unwrap().secret, None);
    }

    #[test]
    fn a_format_or_protocol_of_another_version_needs_another_arto() {
        assert_eq!(
            parse(&json!({"manifestVersion": 3, "id": ["new"]})),
            Err(Error::Unsupported)
        );
        assert_eq!(
            parse(&with("/protocolVersion", json!(2))),
            Err(Error::Unsupported)
        );
    }

    fn engine() -> Value {
        json!({
            "manifestVersion": 2,
            "kind": "engine",
            "id": "llama",
            "name": "llama.cpp engine",
            "version": "0.1.0",
            "protocolVersion": arto_engine::PROTOCOL_VERSION,
            "executables": {
                "aarch64-apple-darwin": {
                    "asset": "arto-engine-llama-aarch64-apple-darwin",
                    "sha256": "b".repeat(64)
                }
            }
        })
    }

    #[test]
    fn a_manifest_says_what_kind_of_program_it_is_and_drivers_need_not() {
        assert_eq!(parse(&slite()).unwrap().kind, Kind::Driver);
        let mut driver = slite();
        driver["manifestVersion"] = json!(2);
        assert_eq!(parse(&driver).unwrap().kind, Kind::Driver);
        driver["kind"] = json!("driver");
        assert_eq!(parse(&driver).unwrap().kind, Kind::Driver);

        let engine = parse(&engine()).unwrap();
        assert_eq!(engine.kind, Kind::Engine);
        assert_eq!(engine.id, "llama");
    }

    #[test]
    fn an_engine_speaks_the_engine_protocol_and_keeps_no_secret() {
        let mut other = engine();
        other["protocolVersion"] = json!(arto_engine::PROTOCOL_VERSION + 1);
        assert_eq!(parse(&other), Err(Error::Unsupported));

        let mut secret = engine();
        secret["secret"] = slite()["secret"].clone();
        assert_eq!(
            parse(&secret),
            Err(Error::InvalidManifest("secret".to_string()))
        );
    }

    #[test]
    fn a_kind_other_than_driver_cannot_hide_in_a_version_1_manifest() {
        let mut engine = engine();
        engine["manifestVersion"] = json!(1);
        assert_eq!(
            parse(&engine),
            Err(Error::InvalidManifest("kind".to_string()))
        );
    }

    #[test]
    fn a_manifest_with_an_unsafe_or_misleading_value_is_refused() {
        for (path, value) in [
            ("/id", json!("../slite")),
            ("/name", json!(" ")),
            ("/name", json!("Slite\u{202e}")),
            ("/name", json!("a".repeat(101))),
            ("/version", json!("")),
            ("/version", json!("1/2")),
            ("/description", json!("a\nb")),
            ("/secret/setting", json!("")),
            ("/secret/setting", json!("api key")),
            ("/secret/label", json!({"ja": "API キー"})),
            ("/secret/hint", json!({"en": ""})),
            ("/executables/aarch64-apple-darwin/sha256", json!("abc")),
            (
                "/executables/aarch64-apple-darwin/sha256",
                json!("g".repeat(64)),
            ),
        ] {
            let parsed = parse(&with(path, value.clone()));
            assert!(
                matches!(parsed, Err(Error::InvalidManifest(_))),
                "{path} = {value}: {parsed:?}"
            );
        }
    }

    #[test]
    fn an_asset_is_a_file_of_the_release_and_nowhere_else() {
        for asset in [
            "",
            "..",
            ".hidden",
            "../v0/driver",
            "a/b",
            "a\\b",
            "a?b",
            "a#b",
            "a%2fb",
            "https://example.com/driver",
        ] {
            let parsed = parse(&with(
                "/executables/aarch64-apple-darwin/asset",
                json!(asset),
            ));
            assert!(matches!(parsed, Err(Error::InvalidManifest(_))), "{asset}");
        }
    }

    #[test]
    fn a_text_is_read_in_the_readers_language_or_in_english() {
        let label = parse(&slite()).unwrap().secret.unwrap().label;
        assert_eq!(label.get("ja"), "API キー");
        assert_eq!(label.get("ja-JP"), "API キー");
        assert_eq!(label.get("fr"), "API key");
    }

    #[test]
    fn an_extension_without_a_program_for_this_system_says_so() {
        let mut json = slite();
        json["executables"] = json!({});
        assert_eq!(
            parse(&json).unwrap().executable(),
            Err(Error::NotForThisSystem)
        );
        json["executables"] =
            json!({current_target(): {"asset": "driver", "sha256": "b".repeat(64)}});
        assert_eq!(parse(&json).unwrap().executable().unwrap().asset, "driver");
    }
}
