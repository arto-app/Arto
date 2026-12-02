use percent_encoding::{percent_decode_str, utf8_percent_encode, AsciiSet, NON_ALPHANUMERIC};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::fmt;
use std::path::{Path, PathBuf};
use std::str::FromStr;

/// How a document of a mounted source is written: this scheme, the mount's
/// id, `/`, then the key percent-encoded.
pub const MOUNT_SCHEME: &str = "arto-mount://";

/// Everything but RFC 3986's unreserved characters, so a key's own `/`, `#`
/// or `%` cannot be mistaken for the structure around it.
const KEY: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'.')
    .remove(b'_')
    .remove(b'~');

/// Where a document is: the source it comes from, and what that source
/// calls it.
///
/// Every list Arto keeps of documents — the history, the bookmarks, the
/// highlights, the window it reopens — holds one of these, so a document
/// that is not a file can be kept in them too.
///
/// Written as a string. A file is written as its path, which is what every
/// one of those lists held before there was anything but files, so what they
/// already hold reads back unchanged. A document of a mounted source is
/// written `arto-mount://<mount>/<key>`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Location {
    /// A file on this machine's disk.
    Local(PathBuf),
    /// A document or a folder of a mounted source.
    Remote(RemoteLocation),
}

/// A key in a mounted source: the mount's id from the configuration, and
/// the key its driver gave the document.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct RemoteLocation {
    pub mount: String,
    pub key: String,
}

impl RemoteLocation {
    pub fn new(mount: impl Into<String>, key: impl Into<String>) -> Self {
        Self {
            mount: mount.into(),
            key: key.into(),
        }
    }
}

impl Location {
    /// The name of the document on its own, without where it is kept: a
    /// file's name. A mounted document's name is its title, which only its
    /// driver knows.
    pub fn name(&self) -> Option<String> {
        match self {
            Location::Local(path) => path
                .file_name()
                .map(|name| name.to_string_lossy().into_owned()),
            Location::Remote(_) => None,
        }
    }
}

impl From<PathBuf> for Location {
    fn from(path: PathBuf) -> Self {
        Location::Local(path)
    }
}

impl From<&Path> for Location {
    fn from(path: &Path) -> Self {
        Location::Local(path.to_path_buf())
    }
}

impl From<&PathBuf> for Location {
    fn from(path: &PathBuf) -> Self {
        Location::Local(path.clone())
    }
}

impl From<RemoteLocation> for Location {
    fn from(remote: RemoteLocation) -> Self {
        Location::Remote(remote)
    }
}

impl fmt::Display for RemoteLocation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{MOUNT_SCHEME}{}/{}",
            self.mount,
            utf8_percent_encode(&self.key, KEY)
        )
    }
}

impl fmt::Display for Location {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Location::Local(path) => write!(f, "{}", path.display()),
            Location::Remote(remote) => remote.fmt(f),
        }
    }
}

/// Why a string starting with [`MOUNT_SCHEME`] names no document.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum LocationError {
    #[error("`{0}` names no mount: expected arto-mount://<mount>/<key>")]
    NoMount(String),
    #[error("the key of `{0}` is not percent-encoded UTF-8")]
    MalformedKey(String),
}

impl FromStr for Location {
    type Err = LocationError;

    fn from_str(written: &str) -> Result<Self, Self::Err> {
        let Some(rest) = written.strip_prefix(MOUNT_SCHEME) else {
            return Ok(Location::Local(PathBuf::from(written)));
        };
        let (mount, key) = rest
            .split_once('/')
            .filter(|(mount, _)| !mount.is_empty())
            .ok_or_else(|| LocationError::NoMount(written.to_string()))?;
        let key = percent_decode_str(key)
            .decode_utf8()
            .map_err(|_| LocationError::MalformedKey(written.to_string()))?;
        Ok(Location::Remote(RemoteLocation::new(mount, key)))
    }
}

impl Serialize for Location {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Location::Local(path) => path.serialize(serializer),
            Location::Remote(remote) => serializer.collect_str(remote),
        }
    }
}

/// Never fails on what a string says: one that does not parse as a mounted
/// document is kept as a path that names nothing.
///
/// Locations live in lists read whole — the history, the bookmarks — and a
/// list that fails to read is started again empty and then saved over the
/// one on disk. Refusing one entry would lose every other.
impl<'de> Deserialize<'de> for Location {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let written = String::deserialize(deserializer)?;
        Ok(written
            .parse()
            .unwrap_or_else(|_| Location::Local(PathBuf::from(written))))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn remote(mount: &str, key: &str) -> Location {
        Location::Remote(RemoteLocation::new(mount, key))
    }

    #[test]
    fn a_file_is_written_as_its_path() {
        let location = Location::from(PathBuf::from("/docs/a.md"));

        assert_eq!(serde_json::to_string(&location).unwrap(), r#""/docs/a.md""#);
    }

    #[test]
    fn a_path_written_before_locations_existed_reads_back_as_a_file() {
        let location: Location = serde_json::from_str(r#""/docs/a.md""#).unwrap();

        assert_eq!(location, Location::Local(PathBuf::from("/docs/a.md")));
    }

    #[test]
    fn a_file_is_named_by_its_file_name() {
        assert_eq!(
            Location::from(PathBuf::from("/docs/a.md")).name(),
            Some("a.md".to_string())
        );
        assert_eq!(Location::from(PathBuf::from("/")).name(), None);
    }

    #[test]
    fn a_mounted_document_is_written_as_its_mount_and_its_key() {
        let location = remote("wiki", "Xk2c9");

        assert_eq!(
            serde_json::to_string(&location).unwrap(),
            r#""arto-mount://wiki/Xk2c9""#
        );
        assert_eq!(location.to_string(), "arto-mount://wiki/Xk2c9");
    }

    #[test]
    fn a_mounted_document_reads_back_as_itself() {
        let location = remote("wiki", "Xk2c9");

        let json = serde_json::to_string(&location).unwrap();

        assert_eq!(serde_json::from_str::<Location>(&json).unwrap(), location);
    }

    #[test]
    fn a_key_is_encoded_so_its_own_slashes_and_hashes_stay_in_it() {
        let location = remote("wiki", "guide/setup #2 é");

        let written = location.to_string();

        assert_eq!(written, "arto-mount://wiki/guide%2Fsetup%20%232%20%C3%A9");
        assert_eq!(written.parse::<Location>().unwrap(), location);
    }

    #[test]
    fn the_top_of_a_source_has_an_empty_key() {
        let location = remote("wiki", "");

        assert_eq!(location.to_string(), "arto-mount://wiki/");
        assert_eq!("arto-mount://wiki/".parse::<Location>().unwrap(), location);
    }

    #[test]
    fn a_mounted_document_without_a_mount_is_refused() {
        assert!("arto-mount://wiki".parse::<Location>().is_err());
        assert!("arto-mount:///key".parse::<Location>().is_err());
    }

    #[test]
    fn a_key_that_does_not_decode_to_text_is_refused() {
        assert!("arto-mount://wiki/%FF".parse::<Location>().is_err());
    }

    #[test]
    fn a_list_holding_a_malformed_location_still_reads_and_keeps_it() {
        let list: Vec<Location> =
            serde_json::from_str(r#"["/docs/a.md", "arto-mount://wiki/%FF"]"#).unwrap();

        assert_eq!(
            list,
            [
                Location::Local(PathBuf::from("/docs/a.md")),
                Location::Local(PathBuf::from("arto-mount://wiki/%FF")),
            ]
        );
        assert_eq!(
            serde_json::to_string(&list).unwrap(),
            r#"["/docs/a.md","arto-mount://wiki/%FF"]"#
        );
    }

    #[test]
    fn a_mounted_document_has_no_name_of_its_own() {
        assert_eq!(remote("wiki", "Xk2c9").name(), None);
    }
}
