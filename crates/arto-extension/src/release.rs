use crate::{Error, Manifest, Transport};
use serde::{Deserialize, Serialize};
use std::fmt;
use std::io::Read;
use std::str::FromStr;

const GITHUB: &str = "https://github.com";
const MANIFEST_ASSET: &str = "arto-extension.json";
const MAX_MANIFEST_BYTES: u64 = 64 * 1024;

/// A repository on GitHub, as `owner/repository`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct Repository(String);

impl Repository {
    /// The page the reader can look the extension up on.
    pub fn url(&self) -> String {
        format!("{GITHUB}/{self}")
    }
}

impl FromStr for Repository {
    type Err = Error;

    fn from_str(text: &str) -> Result<Self, Error> {
        let text = text.trim();
        let valid = |part: &str, punctuation: &str| {
            !part.is_empty()
                && part.len() <= 100
                && !part.chars().all(|c| c == '.')
                && part
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || punctuation.contains(c))
        };
        match text.split_once('/') {
            Some((owner, name)) if valid(owner, "-_") && valid(name, "-_.") => {
                Ok(Self(text.to_string()))
            }
            _ => Err(Error::InvalidRepository(text.to_string())),
        }
    }
}

impl TryFrom<String> for Repository {
    type Error = Error;

    fn try_from(text: String) -> Result<Self, Error> {
        text.parse()
    }
}

impl From<Repository> for String {
    fn from(repository: Repository) -> Self {
        repository.0
    }
}

impl fmt::Display for Repository {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// GitHub takes a repository's name in any case.
impl PartialEq for Repository {
    fn eq(&self, other: &Self) -> bool {
        self.0.eq_ignore_ascii_case(&other.0)
    }
}

impl Eq for Repository {}

/// An extension a repository offers, before the reader has accepted it.
///
/// It names one release, so what is installed is what the reader was shown
/// even when a newer one comes out in between.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Offer {
    pub repository: Repository,
    pub manifest: Manifest,
    /// Where the files of the release are.
    pub(crate) files: String,
}

/// The releases of repositories on GitHub.
#[derive(Debug, Clone)]
pub struct Releases<T> {
    host: String,
    pub(crate) transport: T,
}

impl<T: Transport> Releases<T> {
    pub fn on_github(transport: T) -> Self {
        Self::on(GITHUB, transport)
    }

    /// Releases on another server that lays them out as GitHub does.
    #[doc(hidden)]
    pub fn on(host: impl Into<String>, transport: T) -> Self {
        Self {
            host: host.into(),
            transport,
        }
    }

    /// What the latest release of `repository`, prereleases aside, offers.
    pub fn latest(&self, repository: &Repository) -> Result<Offer, Error> {
        let missing = || Error::NotFound(repository.to_string());
        let host = &self.host;
        let release = self
            .transport
            .locate(&format!("{host}/{repository}/releases/latest"))?
            .ok_or_else(missing)?;
        let files = files_of(host, repository, &release)?.ok_or_else(missing)?;
        let manifest = {
            let mut json = Vec::new();
            self.transport
                .open(&format!("{files}/{MANIFEST_ASSET}"))?
                .ok_or_else(missing)?
                .take(MAX_MANIFEST_BYTES + 1)
                .read_to_end(&mut json)
                .map_err(|error| Error::Unreachable(error.to_string()))?;
            if json.len() as u64 > MAX_MANIFEST_BYTES {
                return Err(Error::TooLarge);
            }
            Manifest::parse(json)?
        };
        manifest.executable()?;
        Ok(Offer {
            repository: repository.clone(),
            manifest,
            files,
        })
    }
}

/// Where the files are of the release whose page is at `url`; `None` when it
/// is not the page of a release.
fn files_of(host: &str, asked: &Repository, url: &str) -> Result<Option<String>, Error> {
    let Some(path) = url
        .strip_prefix(host)
        .and_then(|rest| rest.strip_prefix('/'))
    else {
        return Ok(None);
    };
    let mut parts = path.splitn(3, '/');
    let (Some(owner), Some(name), Some(page)) = (parts.next(), parts.next(), parts.next()) else {
        return Ok(None);
    };
    // GitHub answers for a repository under the names it had before. What the
    // reader is asked to trust is the owner they are shown.
    let found: Repository = format!("{owner}/{name}").parse()?;
    if found != *asked {
        return Err(Error::Moved {
            from: asked.to_string(),
            to: found.to_string(),
        });
    }
    let tag = page.strip_prefix("releases/tag/").filter(|tag| {
        !tag.is_empty() && !tag.contains(['?', '#']) && !tag.split('/').any(|part| part == "..")
    });
    Ok(tag.map(|tag| format!("{host}/{found}/releases/download/{tag}")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fake::{manifest, FakeHost, REPOSITORY};

    fn repository() -> Repository {
        REPOSITORY.parse().unwrap()
    }

    #[test]
    fn a_repository_is_an_owner_and_a_name() {
        for text in ["arto-app/arto-driver-slite", " a/b.c_d ", "A1/x"] {
            assert_eq!(text.parse::<Repository>().unwrap().to_string(), text.trim());
        }
        for text in [
            "",
            "slite",
            "/",
            "a/",
            "/b",
            "a/b/c",
            "a/..",
            "../b",
            "a b/c",
            "a/b?c",
            "a/b#c",
            "a/%2e",
            "https://github.com/a/b",
        ] {
            assert!(
                matches!(text.parse::<Repository>(), Err(Error::InvalidRepository(_))),
                "{text}"
            );
        }
    }

    #[test]
    fn the_latest_release_is_offered_with_its_manifest() {
        let host = FakeHost::releasing("v1", &manifest("0.1.0", b"program"), b"program");
        let offer = host.releases().latest(&repository()).unwrap();
        assert_eq!(offer.manifest.version, "0.1.0");
        assert_eq!(offer.repository, repository());
    }

    #[test]
    fn a_repository_without_a_release_or_a_manifest_offers_nothing() {
        let missing = Err(Error::NotFound(REPOSITORY.to_string()));

        assert_eq!(
            FakeHost::default().releases().latest(&repository()),
            missing
        );

        // GitHub leads there when a repository has no release.
        let mut host = FakeHost::default();
        host.redirect("releases/latest", REPOSITORY, "releases");
        assert_eq!(host.releases().latest(&repository()), missing);

        let mut host = FakeHost::default();
        host.redirect("releases/latest", REPOSITORY, "releases/tag/v1");
        assert_eq!(host.releases().latest(&repository()), missing);
    }

    #[test]
    fn a_repository_that_moved_is_not_followed_to_its_new_owner() {
        let mut host = FakeHost::releasing("v1", &manifest("0.1.0", b"program"), b"program");
        host.redirect("releases/latest", "someone/else", "releases/tag/v1");
        assert_eq!(
            host.releases().latest(&repository()),
            Err(Error::Moved {
                from: REPOSITORY.to_string(),
                to: "someone/else".to_string()
            })
        );
    }

    #[test]
    fn a_name_typed_in_another_case_is_the_same_repository() {
        let mut host = FakeHost::releasing("v1", &manifest("0.1.0", b"program"), b"program");
        let typed: Repository = REPOSITORY.to_uppercase().parse().unwrap();
        host.locate_as(&typed.to_string(), REPOSITORY, "releases/tag/v1");
        assert!(host.releases().latest(&typed).is_ok());
        assert_eq!(typed, repository());
    }

    #[test]
    fn an_oversized_manifest_is_refused() {
        let mut json = manifest("0.1.0", b"program").to_string();
        json.push_str(&" ".repeat(MAX_MANIFEST_BYTES as usize));
        let mut host = FakeHost::releasing("v1", &manifest("0.1.0", b"program"), b"program");
        host.serve("v1", MANIFEST_ASSET, json.as_bytes());
        assert_eq!(host.releases().latest(&repository()), Err(Error::TooLarge));
    }

    #[test]
    fn an_extension_that_cannot_run_here_is_not_offered() {
        let mut json = manifest("0.1.0", b"program");
        json["executables"] = serde_json::json!({});
        let host = FakeHost::releasing("v1", &json, b"program");
        assert_eq!(
            host.releases().latest(&repository()),
            Err(Error::NotForThisSystem)
        );
    }
}
