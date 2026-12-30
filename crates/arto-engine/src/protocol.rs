use serde::{Deserialize, Serialize};

/// The version of the protocol this crate speaks, sent in `initialize`.
pub const PROTOCOL_VERSION: u32 = 1;

/// The first request: which protocol and which device, answered with what
/// the engine is and can do.
pub const INITIALIZE: &str = "initialize";
/// Translate texts with a translation model.
pub const TRANSLATE: &str = "engine/translate";
/// Answer texts with a chat model, through its own chat template.
pub const CHAT: &str = "engine/chat";
/// From the engine: how far the model a request needs has loaded.
pub const PROGRESS: &str = "engine/progress";
/// From Arto: give up on a request. LSP's own, so a client that speaks LSP
/// has it already.
pub const CANCEL: &str = "$/cancelRequest";
/// From Arto: the session is over and the engine should exit.
pub const EXIT: &str = "exit";

/// The model file cannot be read, or is not a model this engine loads.
pub const MODEL_UNAVAILABLE: i64 = -32020;
/// No device can run the model: no GPU this build can use, and no CPU
/// backend to fall back on.
pub const DEVICE_UNAVAILABLE: i64 = -32021;
/// The model produced no usable answer for a text.
pub const INVALID_OUTPUT: i64 = -32022;
/// Inference itself failed.
pub const INFERENCE_FAILED: i64 = -32023;
/// This processor lacks instructions the engine was compiled for; the
/// message names them. Answered to `initialize`, before any backend code
/// runs.
pub const CPU_UNSUPPORTED: i64 = -32024;
/// LSP's own: the request was cancelled before it was answered.
pub const REQUEST_CANCELLED: i64 = -32800;

/// Where the engine is to run its models.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Device {
    /// A GPU when the engine finds one it can use, the CPU otherwise.
    #[default]
    Auto,
    /// The CPU alone, even when a GPU is there.
    Cpu,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InitializeParams {
    pub protocol_version: u32,
    #[serde(default)]
    pub device: Device,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InitializeResult {
    pub engine: EngineInfo,
    pub capabilities: Capabilities,
    /// The devices inference can run on, the one it will use first.
    #[serde(default)]
    pub devices: Vec<DeviceInfo>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EngineInfo {
    pub name: String,
    pub version: String,
    /// What runs the models: `metal`, `vulkan`, `cpu`.
    pub backend: String,
}

/// What the engine answers. Arto asks only for what is offered.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Capabilities {
    /// [`TRANSLATE`]
    pub translate: bool,
    /// [`CHAT`]
    pub chat: bool,
    /// How many texts the engine works on at once. Arto gains nothing by
    /// keeping more than this in flight, and the text the reader is looking
    /// at would wait behind them.
    pub concurrency: u32,
    /// Whether [`PROGRESS`] is sent while a model loads.
    pub progress: bool,
    /// What the engine does with the `model` of a request.
    pub model_file: ModelFile,
}

impl Default for Capabilities {
    fn default() -> Self {
        Self {
            translate: false,
            chat: false,
            concurrency: 1,
            progress: false,
            model_file: ModelFile::Unused,
        }
    }
}

/// Whether a request names a model file, and what happens when it does not.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ModelFile {
    /// Every request names one; one without is refused as invalid params.
    Required,
    /// A request may name one; without, the engine uses a model of its own.
    Optional,
    /// The engine answers with a model of its own and ignores the field.
    Unused,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeviceInfo {
    pub name: String,
    pub description: String,
    pub backend: String,
    pub memory_total: u64,
}

/// A language the translator reads or writes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Language {
    En,
    Ja,
}

/// Where a text's language comes from when the destination is fixed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Source {
    Auto,
    En,
    Ja,
}

/// Which way to translate, spelled as `translation.direction` is in Arto's
/// configuration.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Direction {
    /// `"ja-en"`: Japanese to English or English to Japanese, whichever the
    /// text calls for.
    Switch(Switch),
    Fixed {
        from: Source,
        to: Language,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Switch {
    #[serde(rename = "ja-en")]
    JapaneseEnglish,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TranslateParams {
    /// The absolute path of the model. Arto downloaded and checked it; the
    /// engine never reaches the network for one. Left out when the engine's
    /// [`Capabilities::model_file`] says a request needs none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    pub direction: Direction,
    pub texts: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub system: Option<String>,
    /// The context the model is loaded with, in tokens.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_length: Option<u32>,
    pub texts: Vec<String>,
}

/// What [`TRANSLATE`] and [`CHAT`] answer: one entry for each text, in the
/// same order. A text that ends without an answer takes nothing from the
/// others; the request as a whole fails only for what no text can answer.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TextsResult {
    pub texts: Vec<Answer>,
}

/// An answer, or why there is none.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Answer {
    Text { text: String },
    Failed { error: AnswerError },
}

/// Why a text has no answer, with the codes of this protocol.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AnswerError {
    pub code: i64,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProgressParams {
    pub model: String,
    /// How much of the model has loaded, 0 to 1.
    pub loaded: f32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CancelParams {
    pub id: arto_lsp::RequestId,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_direction_is_spelled_as_the_configuration_spells_it() {
        let switch: Direction = serde_json::from_value(json!("ja-en")).unwrap();
        assert_eq!(switch, Direction::Switch(Switch::JapaneseEnglish));
        let fixed: Direction = serde_json::from_value(json!({"from": "auto", "to": "ja"})).unwrap();
        assert_eq!(
            fixed,
            Direction::Fixed {
                from: Source::Auto,
                to: Language::Ja
            }
        );
        assert_eq!(serde_json::to_value(&switch).unwrap(), json!("ja-en"));
    }

    #[test]
    fn initialize_asks_for_any_device_unless_told_otherwise() {
        let params: InitializeParams =
            serde_json::from_value(json!({"protocolVersion": 1})).unwrap();
        assert_eq!(params.device, Device::Auto);
        assert_eq!(
            serde_json::to_value(InitializeParams {
                protocol_version: 1,
                device: Device::Cpu
            })
            .unwrap(),
            json!({"protocolVersion": 1, "device": "cpu"})
        );
    }

    #[test]
    fn an_engine_that_says_nothing_of_itself_offers_nothing() {
        let capabilities: Capabilities = serde_json::from_value(json!({})).unwrap();
        assert_eq!(capabilities, Capabilities::default());
        assert!(!capabilities.translate);
        assert_eq!(capabilities.concurrency, 1);
        assert_eq!(capabilities.model_file, ModelFile::Unused);
    }

    #[test]
    fn each_text_is_answered_or_says_why_it_is_not() {
        let result: TextsResult = serde_json::from_value(json!({
            "texts": [
                {"text": "Hello"},
                {"error": {"code": INVALID_OUTPUT, "message": "ran out of tokens"}}
            ]
        }))
        .unwrap();
        assert_eq!(
            result.texts,
            [
                Answer::Text {
                    text: "Hello".into()
                },
                Answer::Failed {
                    error: AnswerError {
                        code: INVALID_OUTPUT,
                        message: "ran out of tokens".into()
                    }
                }
            ]
        );
    }

    #[test]
    fn a_request_leaves_out_what_it_does_not_set() {
        let params = TranslateParams {
            model: None,
            direction: Direction::Switch(Switch::JapaneseEnglish),
            texts: vec!["a".into()],
        };
        assert_eq!(
            serde_json::to_value(&params).unwrap(),
            json!({"direction": "ja-en", "texts": ["a"]})
        );
        let chat = ChatParams {
            model: Some("/m.gguf".into()),
            system: None,
            context_length: Some(4096),
            texts: vec![],
        };
        assert_eq!(
            serde_json::to_value(&chat).unwrap(),
            json!({"model": "/m.gguf", "contextLength": 4096, "texts": []})
        );
    }
}
