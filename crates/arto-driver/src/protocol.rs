use serde::{Deserialize, Serialize};
use serde_json::Value;

/// The version of the protocol this crate speaks, sent in `initialize`.
pub const PROTOCOL_VERSION: u32 = 1;

/// The first request: what the driver is to serve, and what it is.
pub const INITIALIZE: &str = "initialize";
/// The entries directly under a key.
pub const CHILDREN: &str = "source/children";
/// The text of a document.
pub const READ: &str = "source/read";
/// The key a link written in a document leads to.
pub const RESOLVE: &str = "source/resolve";
/// The bytes of a file a document names, such as an image.
pub const FETCH: &str = "source/fetch";
/// The documents of the whole source that match a query.
pub const SEARCH: &str = "source/search";
/// From the driver: what it answered before may be out of date.
pub const CHANGED: &str = "source/changed";
/// From Arto: the session is over and the driver should exit.
pub const EXIT: &str = "exit";

/// The driver needs the reader to sign in before it can answer. The
/// message says how, in words the reader can act on.
pub const SIGN_IN_REQUIRED: i64 = -32010;
/// Nothing is under the key asked for any more.
pub const NOT_FOUND: i64 = -32011;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InitializeParams {
    pub protocol_version: u32,
    /// What the reader wrote for this mount in Arto's configuration, passed
    /// through untouched: which workspace, which channels.
    #[serde(default)]
    pub settings: Value,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InitializeResult {
    /// The top of the source, which the panel shows as the mount's own row.
    pub root: Entry,
    /// What the driver can do beyond the methods every driver answers.
    #[serde(default)]
    pub capabilities: Capabilities,
}

/// The methods a driver may leave out. Arto asks only for what is offered.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Capabilities {
    /// [`FETCH`]: the files a document names.
    pub fetch: bool,
    /// [`SEARCH`]: a search across the source.
    pub search: bool,
}

/// What a key names: a document, a folder of others, or both at once — a
/// page that has pages under it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EntryKind {
    Document,
    Container,
    Both,
}

impl EntryKind {
    /// Whether it can be read.
    pub fn is_document(self) -> bool {
        matches!(self, Self::Document | Self::Both)
    }

    /// Whether it can be opened to show what is under it.
    pub fn is_container(self) -> bool {
        matches!(self, Self::Container | Self::Both)
    }
}

/// One thing in a source.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Entry {
    pub key: String,
    pub title: String,
    pub kind: EntryKind,
    /// Where the source itself shows it, for the reader to open there.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KeyParams {
    pub key: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChildrenResult {
    /// In the order the source shows them.
    pub entries: Vec<Entry>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReadResult {
    pub title: String,
    /// The document as Markdown. What the source knows about it beyond its
    /// text — its owner, its state, its columns in a table — goes in a
    /// frontmatter block at the top, which Arto shows as a table.
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResolveParams {
    /// The document the link is written in.
    pub from: String,
    /// The link's target as written, without its fragment.
    pub target: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResolveResult {
    /// The key the link leads to, or `None` when it leads nowhere in the
    /// source.
    pub key: Option<String>,
}

/// A file a document names, by the document and the name as written.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FetchParams {
    /// The document the file is named in.
    pub from: String,
    /// The name as written, such as an image's `src`.
    pub target: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FetchResult {
    /// The file's media type, such as `image/png`.
    pub media_type: String,
    /// The file's bytes, in standard Base64.
    pub data: String,
}

/// A file a document names, as [`crate::Client::fetch`] hands it back.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fetched {
    pub media_type: String,
    pub bytes: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchParams {
    /// What the reader typed, as typed.
    pub query: String,
    /// The most entries Arto will show; a driver may send fewer.
    pub limit: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchResult {
    /// The documents that match, best first.
    pub entries: Vec<Entry>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChangedParams {
    /// The keys whose answers may be out of date. Empty means any of them.
    #[serde(default)]
    pub keys: Vec<String>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn an_entry_is_written_in_camel_case_without_an_absent_url() {
        let entry = Entry {
            key: "abc".into(),
            title: "Onboarding".into(),
            kind: EntryKind::Both,
            url: None,
        };

        assert_eq!(
            serde_json::to_value(&entry).unwrap(),
            json!({"key": "abc", "title": "Onboarding", "kind": "both"})
        );
    }

    #[test]
    fn a_page_with_pages_under_it_is_both_read_and_opened() {
        assert!(EntryKind::Both.is_document());
        assert!(EntryKind::Both.is_container());
        assert!(!EntryKind::Container.is_document());
        assert!(!EntryKind::Document.is_container());
    }

    #[test]
    fn changed_without_keys_means_anything() {
        let params: ChangedParams = serde_json::from_value(json!({})).unwrap();

        assert!(params.keys.is_empty());
    }
}
