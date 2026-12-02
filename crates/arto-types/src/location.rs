use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::fmt;
use std::path::{Path, PathBuf};

/// Where a document is: the source it comes from, and what that source
/// calls it.
///
/// Every list Arto keeps of documents — the history, the bookmarks, the
/// highlights, the window it reopens — holds one of these, so a document
/// that is not a file can be kept in them too.
///
/// Written as a string. A file is written as its path, which is what every
/// one of those lists held before there was anything but files, so what they
/// already hold reads back unchanged.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Location {
    /// A file on this machine's disk.
    Local(PathBuf),
}

impl Location {
    /// The name of the document on its own, without where it is kept: a
    /// file's name.
    pub fn name(&self) -> Option<String> {
        match self {
            Location::Local(path) => path
                .file_name()
                .map(|name| name.to_string_lossy().into_owned()),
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

impl fmt::Display for Location {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Location::Local(path) => write!(f, "{}", path.display()),
        }
    }
}

impl Serialize for Location {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Location::Local(path) => path.serialize(serializer),
        }
    }
}

impl<'de> Deserialize<'de> for Location {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let written = String::deserialize(deserializer)?;
        Ok(Location::Local(PathBuf::from(written)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
}
